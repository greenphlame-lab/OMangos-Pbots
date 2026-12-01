//! Blackrock Spire creature scripts (the C++ `blackrock_spire/` tree).
//!
//! Ports **Overlord Wyrmthalak** (`boss_overlord_wyrmthalak`): a melee warlord with Blast Wave,
//! Shout, Cleave, and Knockaway, who at half health calls in two Spirestone/Smolderthorn/Bloodaxe
//! reinforcements that run in from the side alcove and join the fight on arrival. Also **Gyth**,
//! **Pyroguard Emberseer**, the instance backbone, the **Rookery Hatcher**
//! (`npc_rookery_hatcher`): a Rookery melee mob that periodically peels off to Disturb a nearby
//! unhatched egg (releasing its whelps) before returning to the fight, and **The Beast**'s lair
//! triggers ([`TheBeastAi`]): entering the Furnace flees three Blackhand Elites down their DB
//! paths, and crossing toward the dark chamber sends The Beast out onto his patrol.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_spire/`
//! [`boss_overlord_wyrmthalak`].

use rand::Rng;
use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    AI_EVENT_CUSTOM_A, AreaTriggerPlayer, AreaTriggerScript, CreatureScript, ENCOUNTER_DONE,
    ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, EventScript,
    GoUseScript, MapEffect, MapScript, POINT_MOTION_TYPE,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_NONE, TempSpawn};

use crate::dialogue::{DialogueHelper, DialogueStep};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

// ── Gyth (boss_gyth) ────────────────────────────────────────────────────────────────────────────
// upstream: blackrock_spire/boss_gyth.cpp. Warchief Rend Blackhand's chromatic drake, ridden up the
// gauntlet. He hurls Corrosive Acid, Freeze, Flame Breath, and Knock Away; at 50% Lord Victor
// Nefarius buffs him with Chromatic Chaos; and at 11% — held there by death prevention — he summons
// Rend (knocked from the saddle) and becomes killable. (The Nefarius buff needs the instance to hand
// over his guid via `map_select_guid`, and Nefarius taunts as he casts it.)

/// Nefarius's 50% buff, Gyth's mount aura, the Rend summon, and his ability kit. upstream: the
/// `boss_gyth` `SPELL_*` enum.
const SPELL_CHROMATIC_CHAOS: u32 = 16_337;
const SPELL_REND_MOUNTS: u32 = 16_167;
const SPELL_SUMMON_REND: u32 = 16_328;
const SPELL_CORROSIVE_ACID: u32 = 16_359;
const SPELL_GYTH_FREEZE: u32 = 16_350;
const SPELL_GYTH_FLAME_BREATH: u32 = 16_390;
const SPELL_GYTH_KNOCK_AWAY: u32 = 10_101;
/// Lord Victor Nefarius, who buffs Gyth at half health. upstream: `NPC_LORD_VICTOR_NEFARIUS` (10162).
const NPC_LORD_VICTOR_NEFARIUS: u32 = 10_162;
/// Nefarius's line as he buffs Gyth, and the emote as Rend is thrown from the saddle.
/// upstream: `SAY_NEFARIUS_BUFF_GYTH` / `EMOTE_KNOCKED_OFF` (`boss_gyth.cpp`).
const SAY_NEFARIUS_BUFF_GYTH: i32 = -1_229_017;
const EMOTE_GYTH_KNOCKED_OFF: i32 = -1_229_019;

/// upstream: `boss_gythAI`.
pub struct GythAi {
    corrosive_ms: u32,
    freeze_ms: u32,
    flame_ms: u32,
    knock_ms: u32,
    /// Whether Rend has been knocked off (below 11%). upstream: `m_bSummonedRend`.
    summoned_rend: bool,
    /// Whether Nefarius has cast his 50% buff. upstream: `m_bHasChromaticChaos`.
    chromatic_chaos: bool,
}

impl Default for GythAi {
    fn default() -> Self {
        GythAi {
            corrosive_ms: 8_000,
            freeze_ms: 11_000,
            flame_ms: 4_000,
            knock_ms: 23_000,
            summoned_rend: false,
            chromatic_chaos: false,
        }
    }
}

impl CreatureScript for GythAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = GythAi::default();
        // Held above death until Rend is summoned; mounted on the drake. upstream: Reset.
        ctx.set_death_prevention(true);
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_REND_MOUNTS)`.
        let me = ctx.me();
        ctx.cast_with_flags(Some(me), SPELL_REND_MOUNTS, 0);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Rend, summoned off his back, is announced as knocked off the drake. upstream:
        // `JustSummoned` → `DoScriptText(EMOTE_KNOCKED_OFF, pSummoned)`.
        ctx.creature_text(summon, EMOTE_GYTH_KNOCKED_OFF, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();
        // At 50%, Nefarius empowers him with Chromatic Chaos. upstream: the half-health buff.
        if !self.chromatic_chaos
            && ctx.health_pct() < 0.50
            && let Some(nefarius) = ctx.map_select_guid(NPC_LORD_VICTOR_NEFARIUS)
        {
            ctx.creature_cast_triggered(nefarius, me, SPELL_CHROMATIC_CHAOS);
            ctx.creature_text(nefarius, SAY_NEFARIUS_BUFF_GYTH, None);
            self.chromatic_chaos = true;
        }
        if self.corrosive_ms <= diff {
            if ctx.cast(me, SPELL_CORROSIVE_ACID) {
                self.corrosive_ms = 7_000;
            }
        } else {
            self.corrosive_ms -= diff;
        }
        if self.freeze_ms <= diff {
            if ctx.cast(me, SPELL_GYTH_FREEZE) {
                self.freeze_ms = 16_000;
            }
        } else {
            self.freeze_ms -= diff;
        }
        if self.flame_ms <= diff {
            if ctx.cast(me, SPELL_GYTH_FLAME_BREATH) {
                self.flame_ms = 10_500;
            }
        } else {
            self.flame_ms -= diff;
        }
        if self.knock_ms <= diff {
            if ctx.cast(victim, SPELL_GYTH_KNOCK_AWAY) {
                self.knock_ms = 23_000;
            }
        } else {
            self.knock_ms -= diff;
        }
        // At 11%, Rend is knocked from the saddle — drop the mount + death prevention. upstream: the
        // Summon Rend gate.
        if !self.summoned_rend && ctx.health_pct() < 0.11 && ctx.cast(me, SPELL_SUMMON_REND) {
            ctx.set_death_prevention(false);
            ctx.remove_aura(SPELL_REND_MOUNTS);
            self.summoned_rend = true;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_overlord_wyrmthalak`.
const SPELL_BLASTWAVE: u32 = 11_130;
const SPELL_SHOUT: u32 = 23_511;
const SPELL_CLEAVE: u32 = 20_691;
const SPELL_KNOCKAWAY: u32 = 20_686;

/// The reinforcement pool — one of these three is rolled per add. upstream: `uSummons`.
const SUMMONS: [u32; 3] = [9583, 9268, 9216];

/// The two spawn alcove points the adds appear at. upstream: `afLocations[0..1]`.
const SUMMON_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-51.6805, -439.831, 78.2874, 4.657),
    (-54.4554, -439.679, 78.2884, 4.657),
];
/// The two destinations the adds run to before engaging. upstream: `afLocations[2..3]`.
const SUMMON_DESTS: [(f32, f32, f32); 2] = [
    (-39.355_38, -513.456_5, 88.472_05),
    (-49.875_88, -511.896_94, 88.195_16),
];
/// The move-point id the adds report on arrival. upstream: `MovePoint(0, …)`.
const POINT_ENGAGE: u32 = 0;
/// The adds despawn after five minutes. upstream: `TEMPSPAWN_TIMED_DESPAWN, 300000`.
const SUMMON_DESPAWN_MS: u32 = 300_000;

/// Rolls one reinforcement entry. upstream: `uSummons[urand(0, 2)]`.
fn random_summon() -> u32 {
    SUMMONS.choose(&mut rand::rng()).copied().unwrap_or(0)
}

/// upstream: `boss_overlordwyrmthalakAI`.
pub struct WyrmthalakAi {
    blastwave_ms: u32,
    shout_ms: u32,
    cleave_ms: u32,
    knockaway_ms: u32,
    /// Whether the half-health reinforcements have been called. upstream: `m_bSummoned`.
    summoned: bool,
    /// Which destination the next arriving add takes (0 then 1). upstream: the `pGuard1`/`pGuard2`
    /// split.
    arrivals: usize,
}

impl Default for WyrmthalakAi {
    fn default() -> Self {
        WyrmthalakAi {
            blastwave_ms: 20_000,
            shout_ms: 2_000,
            cleave_ms: 6_000,
            knockaway_ms: 12_000,
            summoned: false,
            arrivals: 0,
        }
    }
}

impl CreatureScript for WyrmthalakAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = WyrmthalakAi::default();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Each reinforcement runs to its spot in the room; the attack opens on arrival.
        if SUMMONS.contains(&entry) {
            let index = self.arrivals.min(SUMMON_DESTS.len() - 1);
            self.arrivals += 1;
            if let Some(&(x, y, z)) = SUMMON_DESTS.get(index) {
                // upstream: `pGuard->SetWalk(false)` + `MovePoint(0, afLocations[2 + i])`.
                ctx.set_creature_walk(summon, false);
                ctx.move_summon_to(summon, x, y, z, POINT_ENGAGE);
            }
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // upstream: `JustSummoned` → `AttackStart(SelectAttackingTarget(RANDOM))`, deferred to the
        // add's arrival so it runs in before engaging.
        if point == POINT_ENGAGE
            && let Some(target) = ctx.random_attacker().or_else(|| ctx.victim())
        {
            ctx.start_attack(summon, target);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // The timed abilities reset unconditionally (the C++ does not gate them on CAST_OK).
        if self.blastwave_ms <= diff {
            ctx.cast(me, SPELL_BLASTWAVE);
            self.blastwave_ms = 20_000;
        } else {
            self.blastwave_ms -= diff;
        }
        if self.shout_ms <= diff {
            ctx.cast(me, SPELL_SHOUT);
            self.shout_ms = 10_000;
        } else {
            self.shout_ms -= diff;
        }
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim() {
                ctx.cast(victim, SPELL_CLEAVE);
            }
            self.cleave_ms = 7_000;
        } else {
            self.cleave_ms -= diff;
        }
        if self.knockaway_ms <= diff {
            ctx.cast(me, SPELL_KNOCKAWAY);
            self.knockaway_ms = 14_000;
        } else {
            self.knockaway_ms -= diff;
        }
        // At half health, call in two reinforcements from the side alcove. `health_pct` is a
        // 0.0–1.0 fraction. upstream: `GetHealthPercent() < 51.0f`.
        if !self.summoned && ctx.health_pct() < 0.51 {
            for &spawn in &SUMMON_SPAWNS {
                let entry = random_summon();
                ctx.summon_at(
                    entry,
                    spawn,
                    TempSpawn::timed(SUMMON_DESPAWN_MS),
                    None,
                    None,
                );
            }
            self.summoned = true;
        }
    }
}

// ── Pyroguard Emberseer (boss_pyroguard_emberseer) ──────────────────────────────────────────────
// upstream: blackrock_spire/boss_pyroguard_emberseer.cpp. He channels — unselectable and immune,
// caged by the Blackhand Incarcerators — and grows one stack each time a raider frees him; at full
// strength he transforms, drops his immunity, and engages with Fire Nova, Flame Buffet, and
// Pyroblast. (The grow pulses arrive as `EVENT_EMBERSEER_GROW` notifies from his Emberseer Growing
// aura's 16049 pulses; he emotes at the halfway stack and again, with his "free" line, at full.)

/// `UNIT_FIELD_FLAGS` bits that hold him uninteractible + immune while channeling. upstream: Unit.h.
const EMBERSEER_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
const EMBERSEER_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

/// His encounter slot. upstream: `blackrock_spire.h` `TYPE_EMBERSEER`.
const TYPE_EMBERSEER: u32 = 1;
/// Growth stacks to full strength. upstream: `MAX_GROWING_STACKS`.
const EMBERSEER_MAX_STACKS: u32 = 20;
/// His growth announcements: halfway, full strength, and his line on breaking free.
/// upstream: `EMOTE_NEAR` / `EMOTE_FULL` / `SAY_FREE` (`boss_pyroguard_emberseer.cpp`).
const EMOTE_EMBERSEER_NEAR: i32 = -1_229_001;
const EMOTE_EMBERSEER_FULL: i32 = -1_229_002;
const SAY_EMBERSEER_FREE: i32 = -1_229_003;
const SPELL_EMBERSEER_FIRE_SHIELD: u32 = 13_377;
const SPELL_EMBERSEER_FULL_STRENGTH: u32 = 16_047;
const SPELL_EMBERSEER_BONUS_DAMAGE: u32 = 16_534;
const SPELL_EMBERSEER_TRANSFORM: u32 = 16_052;
const SPELL_EMBERSEER_FIRE_NOVA: u32 = 23_462;
const SPELL_EMBERSEER_FLAME_BUFFET: u32 = 23_341;
const SPELL_EMBERSEER_PYROBLAST: u32 = 20_228;
/// One growth pulse — Emberseer Growing (16049) telling his AI he grew a stack. upstream:
/// `AI_EVENT_CUSTOM_A`, sent by the spell's dummy effect.
const EVENT_EMBERSEER_GROW: u32 = AI_EVENT_CUSTOM_A;

/// upstream: `boss_pyroguard_emberseerAI`.
pub struct EmberseerAi {
    fire_nova_ms: u32,
    flame_buffet_ms: u32,
    pyroblast_ms: u32,
    growing_stacks: u32,
    /// `true` once he reaches full strength and engages. upstream: the full-grow transform.
    transformed: bool,
}

impl Default for EmberseerAi {
    fn default() -> Self {
        EmberseerAi {
            fire_nova_ms: 6_000,
            flame_buffet_ms: 3_000,
            pyroblast_ms: 14_000,
            growing_stacks: 0,
            transformed: false,
        }
    }
}

impl CreatureScript for EmberseerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = EmberseerAi::default();
        // Caged + immune while channeling. upstream: UNINTERACTIBLE | IMMUNE_TO_PLAYER + Fire Shield.
        ctx.set_unit_flag(EMBERSEER_FLAG_UNINTERACTIBLE, true);
        ctx.set_unit_flag(EMBERSEER_FLAG_IMMUNE_TO_PLAYER, true);
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_FIRE_SHIELD, CAST_TRIGGERED | …)`.
        ctx.cast_with_flags(
            Some(ctx.me()),
            SPELL_EMBERSEER_FIRE_SHIELD,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Each freed incarcerator grows him a stack; at full strength he transforms + engages.
        // upstream: `DoHandleEmberseerGrowing`.
        if event != EVENT_EMBERSEER_GROW || self.transformed {
            return;
        }
        self.growing_stacks += 1;
        if self.growing_stacks == EMBERSEER_MAX_STACKS / 2 {
            ctx.script_text(EMOTE_EMBERSEER_NEAR, None);
        }
        if self.growing_stacks < EMBERSEER_MAX_STACKS {
            return;
        }
        self.transformed = true;
        ctx.script_text(EMOTE_EMBERSEER_FULL, None);
        ctx.script_text(SAY_EMBERSEER_FREE, None);
        // upstream: three `DoCastSpellIfCan(m_creature, …, CAST_TRIGGERED)`.
        ctx.cast_triggered_at_self(SPELL_EMBERSEER_FULL_STRENGTH);
        ctx.cast_triggered_at_self(SPELL_EMBERSEER_BONUS_DAMAGE);
        ctx.cast_triggered_at_self(SPELL_EMBERSEER_TRANSFORM);
        ctx.set_unit_flag(EMBERSEER_FLAG_UNINTERACTIBLE, false);
        ctx.set_unit_flag(EMBERSEER_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.map_set_data(TYPE_EMBERSEER, ENCOUNTER_IN_PROGRESS);
        ctx.set_in_combat_with_zone();
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_EMBERSEER, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_EMBERSEER, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.fire_nova_ms <= diff {
            if ctx.cast(me, SPELL_EMBERSEER_FIRE_NOVA) {
                self.fire_nova_ms = 6_000;
            }
        } else {
            self.fire_nova_ms -= diff;
        }
        if self.flame_buffet_ms <= diff {
            if ctx.cast(me, SPELL_EMBERSEER_FLAME_BUFFET) {
                self.flame_buffet_ms = 14_000;
            }
        } else {
            self.flame_buffet_ms -= diff;
        }
        if self.pyroblast_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_EMBERSEER_PYROBLAST)
            {
                self.pyroblast_ms = 15_000;
            }
        } else {
            self.pyroblast_ms -= diff;
        }
    }
}

// ── npc_rookery_hatcher (the Rookery whelp-hatcher) ──────────────────────────────────────────────
// upstream: instance_blackrock_spire.cpp `npc_rookery_hatcherAI`. A Rookery melee mob (Strike +
// Sunder Armor) that, between swings, breaks off to walk to the nearest unhatched Rookery Egg and
// Disturb it — releasing its whelps — before returning to the fight.

const SPELL_HATCHER_STRIKE: u32 = 15_580;
const SPELL_HATCHER_SUNDER_ARMOR: u32 = 15_572;
/// Activates a Rookery Egg (releasing its whelps). upstream: `SPELL_DISTURB_EGGS`.
const SPELL_DISTURB_EGGS: u32 = 15_746;
/// The Rookery Egg gameobject the hatcher disturbs. upstream: `GO_ROOKERY_EGG`.
const GO_ROOKERY_EGG: u32 = 175_124;
/// How far the hatcher looks for an egg. upstream: the `20.0f` grid search in `DoFindNewEgg`.
const ROOKERY_EGG_RANGE: f32 = 20.0;
/// The point id reported when the hatcher reaches an egg. upstream: `MovePoint(1, …)`.
const ROOKERY_EGG_POINT: u32 = 1;
/// The pause at the egg after disturbing it, before returning to the fight. upstream: `uiWaitTimer`.
const HATCHER_WAIT_MS: u32 = 2_000;

/// upstream: `npc_rookery_hatcherAI` — Strike / Sunder Armor in melee, periodically peeling off to
/// Disturb a nearby unhatched egg (walking to it with combat movement suspended, then resuming).
#[derive(Default)]
pub struct RookeryHatcherAi {
    strike_ms: u32,
    sunder_armor_ms: u32,
    disturb_eggs_ms: u32,
    /// Counts down at the egg before the hatcher resumes chasing. upstream: `uiWaitTimer`.
    wait_ms: u32,
    /// Whether the hatcher is currently walking to an egg (its combat movement is suspended).
    /// upstream: `m_bIsMovementActive`.
    moving_to_egg: bool,
}

impl CreatureScript for RookeryHatcherAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.strike_ms = urand(5_000, 7_000);
        self.sunder_armor_ms = 5_000;
        self.disturb_eggs_ms = urand(8_000, 10_000);
        self.wait_ms = 0;
        self.moving_to_egg = false;
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Reached the egg: stop, disturb it, and pause before heading back. upstream: `MovementInform`
        // (MoveIdle + Disturb Eggs + the 2 s wait). Combat movement stays off until the wait elapses.
        if move_type != POINT_MOTION_TYPE || point_id != ROOKERY_EGG_POINT {
            return;
        }
        self.moving_to_egg = false;
        self.wait_ms = HATCHER_WAIT_MS;
        let me = ctx.me();
        if ctx.cast(me, SPELL_DISTURB_EGGS) {
            self.disturb_eggs_ms = urand(7_500, 10_000);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // While walking to an egg the hatcher does nothing else. upstream: the `m_bIsMovementActive`
        // early-out.
        if ctx.victim().is_none() || self.moving_to_egg {
            return;
        }
        // The post-disturb pause; when it elapses, combat movement (chase) resumes. upstream: the
        // `uiWaitTimer` → `MoveChase` block.
        if self.wait_ms > 0 {
            if self.wait_ms <= diff {
                self.wait_ms = 0;
                ctx.set_combat_movement(true);
            } else {
                self.wait_ms -= diff;
            }
        }
        if let Some(victim) = ctx.victim() {
            if self.strike_ms <= diff {
                if ctx.cast(victim, SPELL_HATCHER_STRIKE) {
                    self.strike_ms = urand(4_000, 6_000);
                }
            } else {
                self.strike_ms -= diff;
            }
            if self.sunder_armor_ms <= diff {
                if ctx.cast(victim, SPELL_HATCHER_SUNDER_ARMOR) {
                    self.sunder_armor_ms = 5_000;
                }
            } else {
                self.sunder_armor_ms -= diff;
            }
        }
        // Time to disturb another egg: run to the nearest untouched one with chase suspended.
        // upstream: the `uiDisturbEggsTimer` → `DoFindNewEgg` (the timer resets on the disturb cast;
        // `SetWalk(false)` + `MovePoint(1, contact point)`).
        if self.disturb_eggs_ms <= diff {
            if let Some((x, y, z)) =
                ctx.nearest_available_gameobject(GO_ROOKERY_EGG, ROOKERY_EGG_RANGE)
            {
                ctx.set_combat_movement(false);
                ctx.set_walk(false);
                ctx.move_to_point(x, y, z, ROOKERY_EGG_POINT);
                self.moving_to_egg = true;
            }
        } else {
            self.disturb_eggs_ms -= diff;
        }
    }
}

// ── instance_blackrock_spire (backbone) ──────────────────────────────────────────────────────────
// upstream: instance_blackrock_spire.cpp. Ports the six encounter slots and the door surface:
// Pyroguard Emberseer's combat door + exit (he is ported and drives `TYPE_EMBERSEER`), the Stadium
// (Gyth) combat/exit doors, the Rookery room-event entrance door, and Drakkisath's twin exit doors on
// his death. The full Stadium arena event is ported here (Nefarius's commentary `DialogueHelper`, the
// seven trash waves with their 5 % announcer death-taunts, Gyth, then Rend on his fall, with a wipe
// failing it). The surrounding scripted chains are ported too: the Hall-of-Binding room-rune gauntlet
// (`TYPE_ROOM_EVENT` — the seven Blackhand-garrison rooms, each lighting its rune as it clears, opening
// Emberseer's door when all are down), the Emberseer-freeing incarcerator/rune layer (`TYPE_EMBERSEER`
// — the altar `SPECIAL` freeing the captors + driving his growth, the `IN_PROGRESS` door seal, the
// `DONE` rune-light + exit, and the `FAIL` captor-respawn + rune-reset), and the Solakar Flamewreath
// wave summon (`TYPE_FLAMEWREATH` — the Father Flame brazier arming six Rookery add waves, then
// Solakar). `TYPE_VALTHALAK` (slot 5) is a bare data slot: no BRS instance encounter scripts it in
// either oracle — its only script is the unrelated `InstillLordValthalaksSpirit` world spell — so it
// falls through to the generic store. The Stadium's 12 balcony spectators are summoned at their
// staging spots and file down to their seats (a passive `REACT_DEFENSIVE` crowd via
// `SummonReactiveActor` + per-summon `CreatureMoveToPoint`, tracked and despawned when the event
// ends). Between waves Rend now paces to his prep spot and despawns 5 s later while Nefarius resumes
// his balcony walk (the `DespawnCreatureAfter` verb). Each wave mob (and Gyth) is walked from its
// east-wall spawn to the arena center on create, so the waves charge the raid holding the floor; a
// wipe despawns every evading arena summon (and a live Gyth) so retries start clean; and the victory
// outro walks Nefarius off the balcony to Rend's exit and despawns him 5 s later. BRS *is* a saved
// instance (`instance_template.reset_delay = 3` for map 229), so all six slots round-trip through
// `instance.data`: `persisted_state`/`restore_state` are the `Save()`/`Load()` pair, with an
// interrupted encounter demoted `IN_PROGRESS` → `NOT_STARTED` by `decode_instance_data`, and
// `on_object_create` re-opening the three doors a completed slot leaves open.

/// BRS encounter slots (0-based — the index *is* the type). upstream: `blackrock_spire.h` `TYPE_*`.
/// `TYPE_EMBERSEER` (1) is defined with his boss above; the rest the instance names here.
const TYPE_ROOM_EVENT: u32 = 0;
const TYPE_FLAMEWREATH: u32 = 2;
const TYPE_STADIUM: u32 = 3;
const TYPE_DRAKKISATH: u32 = 4;
/// upstream: `MAX_ENCOUNTER` (slots 0..=5, including Valthalak at 5).
const BRS_MAX_ENCOUNTER: usize = 6;

/// Solakar Flamewreath / Drakkisath, whose deaths complete their slots. upstream: `NPC_*`.
const NPC_SOLAKAR_FLAMEWREATH: u32 = 10_264;
const NPC_DRAKKISATH: u32 = 10_363;

/// The Rookery room-event door, opened when the event completes. upstream: `GO_EMBERSEER_IN`.
const GO_EMBERSEER_IN: u32 = 175_244;

// ── The Hall of Binding room event (the seven Blackhand-summoner rooms before Emberseer) ──────────
/// The two Blackhand mobs that garrison the seven rooms. upstream: `NPC_BLACKHAND_SUMMONER` /
/// `NPC_BLACKHAND_VETERAN`.
const NPC_BLACKHAND_SUMMONER: u32 = 9818;
const NPC_BLACKHAND_VETERAN: u32 = 9819;
/// The trigger that, on entering Upper Blackrock Spire, sorts the room mobs and starts the event.
/// It also gates the door to the upper spire on the Seal of Ascension. upstream:
/// `AREATRIGGER_ENTER_UBRS` (`areatrigger` 2046).
const AREATRIGGER_ENTER_UBRS: u32 = 2046;
/// The key that opens the door to the upper spire when carried across the entrance trigger.
/// upstream: `ITEM_SEAL_OF_ASCENSION`.
const ITEM_SEAL_OF_ASCENSION: u32 = 12_344;
/// The Dragonspine door to the upper spire, opened last after its six braziers flare in pairs.
/// upstream: `GO_DRAGONSPINE`.
const GO_DRAGONSPINE: u32 = 164_725;
/// The six braziers that flare in pairs before the Dragonspine door opens. upstream:
/// `GO_BRAZIER_1` … `GO_BRAZIER_6`.
const GO_BRAZIERS: [u32; 6] = [175_528, 175_529, 175_530, 175_531, 175_532, 175_533];
/// Sentinel `SetData` type the Seal gate sets to start the Dragonspine door sequence. Deliberately
/// outside the persisted `encounter` array (a transient, session-only door), so it is never stored.
const TYPE_DRAGONSPINE_DOOR: u32 = 100;
/// The seven room rune-braziers, each lit when its room is cleared. upstream: `GO_ROOM_1_RUNE` …
/// `GO_ROOM_7_RUNE` (paired with their fixed spawn positions, below).
const MAX_ROOMS: usize = 7;
const ROOM_RUNE_ENTRIES: [u32; MAX_ROOMS] = [
    175_197, 175_199, 175_195, 175_200, 175_198, 175_196, 175_194,
];
/// The rune positions (x, y) — the room mobs garrison within [`ROOM_SORT_RADIUS`] of one. upstream:
/// the `gameobject` spawns of the rune entries above. (Z is irrelevant to the 2-D proximity sort.)
const ROOM_RUNE_POSITIONS: [(f32, f32); MAX_ROOMS] = [
    (125.36, -340.47), // room 1 (175197)
    (155.33, -353.04), // room 2 (175199)
    (124.78, -298.04), // room 3 (175195)
    (155.32, -286.07), // room 4 (175200)
    (215.16, -334.73), // room 5 (175198)
    (228.80, -301.54), // room 6 (175196)
    (192.74, -258.39), // room 7 (175194)
];
/// How close a mob must be to a rune to count as garrisoning that room. upstream: the `GetDistance < 10`.
const ROOM_SORT_RADIUS: f32 = 10.0;

// ── The Solakar Flamewreath wave event (the Rookery's Father Flame brazier) ───────────────────────
/// The Rookery adds (one or two per wave) and the brazier that arms the event. upstream:
/// `NPC_ROOKERY_GUARDIAN` / `NPC_ROOKERY_HATCHER` / the `go_father_flame` (175245).
const NPC_ROOKERY_GUARDIAN: u32 = 10_258;
const NPC_ROOKERY_HATCHER: u32 = 10_683;
/// Where the waves (and finally Solakar) pour out. upstream: `rookeryEventSpawnPos`.
const ROOKERY_EVENT_SPAWN: Position = Position {
    map: 229,
    zone: 0,
    x: 51.110_98,
    y: -266.054_9,
    z: 92.878_46,
    orientation: 0.0,
};
/// Six add waves before Solakar; the wave/interval cadence. upstream: the `DoSendNextFlamewreathWave`
/// `< 6` cap and its 30 s / 40 s timers.
const MAX_FLAMEWREATH_WAVES: u8 = 6;
const FLAMEWREATH_WAVE_EARLY_MS: u32 = 30_000;
const FLAMEWREATH_WAVE_LATE_MS: u32 = 40_000;
const FLAMEWREATH_LATE_WAVE: u8 = 4;
/// A Rookery add despawns once dead or five minutes out of combat; Solakar after an hour.
/// upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 300000` / `HOUR * IN_MILLISECONDS`.
const ROOKERY_ADD_DESPAWN_MS: u32 = 300_000;
const SOLAKAR_DESPAWN_MS: u32 = 3_600_000;
/// A first-wave Hatcher's line as the Rookery event starts. upstream: `SAY_ROOKERY_EVENT_START`.
const SAY_ROOKERY_EVENT_START: i32 = -1_229_020;

// ── The Emberseer-freeing event (the altar + the Blackhand Incarcerators + the binding runes) ─────
/// Pyroguard Emberseer (his entry, for the instance's guid store) and his captors. upstream:
/// `NPC_PYROGUARD_EMBERSEER` / `NPC_BLACKHAND_INCARCERATOR`.
const NPC_PYROGUARD_EMBERSEER: u32 = 9816;
const NPC_BLACKHAND_INCARCERATOR: u32 = 10_316;
/// His seven binding runes — lit on his death, reset on a wipe. upstream: `GO_EMBERSEER_RUNE_1` … `_7`.
const EMBERSEER_RUNE_ENTRIES: [u32; 7] = [
    175_266, 175_267, 175_268, 175_269, 175_270, 175_271, 175_272,
];
/// The growth aura the altar has him cast on himself: every 3 s for 60 s it triggers Emberseer
/// Growing (16049), which adds a 5% scale stack and tells his AI. upstream: `SPELL_EMBERSEER_GROWING`.
const SPELL_EMBERSEER_GROWING: u32 = 16_048;
/// His "the ritual begins" emote as the altar frees him. upstream: `EMOTE_BEGIN`.
const EMOTE_EMBERSEER_BEGIN: i32 = -1_229_000;
/// `UNIT_FLAG_IMMUNE_TO_NPC`, paired with `IMMUNE_TO_PLAYER`, holds the incarcerators passive while
/// they channel. upstream: the encage immune flags.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x200;
/// Emberseer's combat door (sealed while he is engaged) + his exit. upstream: `GO_DOORS` / `GO_EMBERSEER_OUT`.
const GO_DOORS: u32 = 175_705;
const GO_EMBERSEER_OUT: u32 = 175_153;
/// The Stadium (Gyth) combat-entry door (sealed during the event) + its exit. upstream:
/// `GO_GYTH_ENTRY_DOOR` / `GO_GYTH_EXIT_DOOR`.
const GO_GYTH_ENTRY_DOOR: u32 = 164_726;
const GO_GYTH_EXIT_DOOR: u32 = 175_186;
/// Drakkisath's twin doors, opened on his death. upstream: `GO_DRAKKISATH_DOOR_1` / `_2`.
const GO_DRAKKISATH_DOOR_1: u32 = 175_946;
const GO_DRAKKISATH_DOOR_2: u32 = 175_947;

// ── The Stadium (Gyth/Rend) arena event. ──
// (`NPC_LORD_VICTOR_NEFARIUS` 10162 — the announcer — is defined with Gyth's boss above.)
/// Warchief Rend Blackhand + his drake Gyth. upstream: `NPC_REND_BLACKHAND` / `NPC_GYTH`.
const NPC_REND_BLACKHAND: u32 = 10_429;
const NPC_GYTH: u32 = 10_339;
/// The arena trash. upstream: `NPC_CHROMATIC_WHELP` / `NPC_CHROMATIC_DRAGON` / `NPC_BLACKHAND_HANDLER`.
const NPC_CHROMATIC_WHELP: u32 = 10_442;
const NPC_CHROMATIC_DRAGON: u32 = 10_447;
const NPC_BLACKHAND_HANDLER: u32 = 10_742;
/// The Gyth combat door, held shut while the arena event runs. upstream: `GO_GYTH_COMBAT_DOOR`.
const GO_GYTH_COMBAT_DOOR: u32 = 175_185;
/// The area trigger that opens the arena event. upstream: `AREATRIGGER_STADIUM`.
const AREATRIGGER_STADIUM: u32 = 2_026;
/// Nefarius's hostile faction + Rend's player-immune flag while they announce. upstream:
/// `FACTION_BLACK_DRAGON` / `UNIT_FLAG_IMMUNE_TO_PLAYER`.
const FACTION_BLACK_DRAGON: u32 = 103;
const STADIUM_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// The announce lines. upstream: `SAY_NEFARIUS_INTRO_1`/`_2`/`_LOSE1`/`_WARCHIEF`/`_VICTORY`,
/// `SAY_REND_ATTACK`.
const SAY_NEFARIUS_INTRO_1: i32 = -1_229_004;
const SAY_NEFARIUS_INTRO_2: i32 = -1_229_005;
const SAY_NEFARIUS_LOSE1: i32 = -1_229_014;
const SAY_REND_ATTACK: i32 = -1_229_015;
const SAY_NEFARIUS_WARCHIEF: i32 = -1_229_016;
const SAY_NEFARIUS_VICTORY: i32 = -1_229_018;
/// Nefarius's eight arena death-taunts — one rolled (at 5 %) when a trash mob falls. upstream:
/// `SAY_NEFARIUS_TAUNT1`…`_8`.
const NEFARIUS_TAUNTS: [i32; 8] = [
    -1_229_006, -1_229_008, -1_229_009, -1_229_010, -1_229_013, -1_229_021, -1_229_022, -1_229_023,
];
/// Rend's four arena death-taunts — one rolled (at 5 %) when a trash mob falls. upstream:
/// `SAY_REND_TAUNT1`…`_4`.
const REND_TAUNTS: [i32; 4] = [-1_229_007, -1_229_011, -1_229_012, -1_229_024];
/// Trash waves before Gyth. upstream: `MAX_STADIUM_WAVES`.
const MAX_STADIUM_WAVES: u8 = 7;
/// Wave / Gyth-prep pacing. upstream: the `m_uiStadiumEventTimer` values.
const STADIUM_FIRST_WAVE_MS: u32 = 1_000;
const STADIUM_WAVE_INTERVAL_MS: u32 = 60_000;
const STADIUM_GYTH_PREP_MS: u32 = 30_000;
/// Where the trash spawns / Gyth spawns / Nefarius + Rend are summoned. upstream: `aStadiumLocs`.
#[expect(
    clippy::approx_constant,
    reason = "DB orientation 3.14, not an approximation of PI"
)]
const STADIUM_WAVE_SPAWN: Position = Position {
    map: 229,
    zone: 0,
    x: 210.00,
    y: -420.30,
    z: 110.94,
    orientation: 3.14,
};
const STADIUM_GYTH_SPAWN: Position = Position {
    map: 229,
    zone: 0,
    x: 210.14,
    y: -397.54,
    z: 111.1,
    orientation: 0.0,
};
const STADIUM_NEFARIUS_SPAWN: Position = Position {
    map: 229,
    zone: 0,
    x: 164.63,
    y: -444.04,
    z: 121.97,
    orientation: 3.22,
};
const STADIUM_REND_SPAWN: Position = Position {
    map: 229,
    zone: 0,
    x: 161.01,
    y: -443.73,
    z: 121.97,
    orientation: 6.26,
};
/// Where Rend strides off to as Gyth is readied — and where Nefarius exits after the victory
/// outro (`aStadiumLocs[6]`, "Rend move position") — how long each lingers there, and the (inert,
/// time-driven exit) arrival point. upstream: `pRend->MovePoint(aStadiumLocs[6])` +
/// `ForcedDespawn(5000)`, and the trailing `NPC_REND_BLACKHAND` dialogue marker's
/// `pNefarius->MovePoint(aStadiumLocs[6])` + `ForcedDespawn(5000)`.
const STADIUM_REND_PREP: Position = Position {
    map: 229,
    zone: 0,
    x: 165.74,
    y: -466.46,
    z: 116.80,
    orientation: 0.0,
};
const STADIUM_REND_DESPAWN_MS: u32 = 5_000;
const POINT_REND_PREP: u32 = 100;
/// The center of the arena floor every wave mob — and Gyth — is walked to on spawn, pulling it
/// onto the raid instead of idling at the east wall. upstream: `aStadiumLocs[2]`.
const STADIUM_CENTER: Position = Position {
    map: 229,
    zone: 0,
    x: 163.62,
    y: -420.33,
    z: 110.47,
    orientation: 0.0,
};
/// Nefarius's balcony announce spot: he walks here as the waves start and returns here (dropping
/// his pacing) as Gyth takes the field. upstream: `aStadiumLocs[5]`.
const STADIUM_NEFARIUS_MOVE: Position = Position {
    map: 229,
    zone: 0,
    x: 164.64,
    y: -443.30,
    z: 121.97,
    orientation: 1.61,
};
/// Wave-mob scatter around the spawn anchor / the arena center (the x is clamped to the anchor's —
/// upstream's half-circle trick against the rectangular arena). upstream: the
/// `GetRandomPoint(aStadiumLocs[0], 7.0f)` / `GetRandomPoint(aStadiumLocs[2], 5.0f)` +
/// `std::min` pairs in `DoSendNextStadiumWave`.
const STADIUM_SPAWN_SCATTER: f32 = 7.0;
const STADIUM_CENTER_SCATTER: f32 = 5.0;
/// The (inert) arrival point id of the stadium walk-ins. upstream: `MovePoint(0, …)`.
const POINT_STADIUM: u32 = 0;

/// A spectator Blackhand Elite (the rest of the crowd are Veterans). upstream: `NPC_BLACKHAND_ELITE`.
const NPC_BLACKHAND_ELITE: u32 = 10_317;
/// `REACT_DEFENSIVE` — the spectators watch passively and never open combat. upstream:
/// `REACT_DEFENSIVE`.
const REACT_DEFENSIVE: u8 = 1;
/// The twelve arena spectators (ten Veterans + two Elites in slots 4 and 10). upstream:
/// `aStadiumSpectators`.
const STADIUM_SPECTATORS: [u32; 12] = [
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_ELITE,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_ELITE,
    NPC_BLACKHAND_VETERAN,
    NPC_BLACKHAND_VETERAN,
];
/// The twelve balcony seats `(x, y, z, facing)` the spectators file down to and occupy, facing the
/// arena floor. They are summoned at [`STADIUM_SPECTATOR_SPAWNS`], turned to the seat's facing on
/// the spot, and walk here. The upstream orientations are stored negative; normalised here into
/// `[0, 2π)`. upstream: `aSpectatorsTargetLocs`.
const STADIUM_SPECTATOR_SEATS: [(f32, f32, f32, f32); 12] = [
    (160.619, -395.826, 121.9752, 4.780_588),
    (162.1428, -395.1175, 121.9751, 4.605_655),
    (158.6822, -395.7097, 121.9753, 4.495_208),
    (164.384, -395.3787, 121.9751, 4.780_588),
    (156.9669, -395.2188, 121.9752, 4.604_523),
    (166.2515, -395.0366, 121.975, 4.491_718),
    (143.814, -396.7092, 121.9753, 4.881_825),
    (145.3893, -396.1959, 121.9752, 4.863_706),
    (142.1598, -396.0284, 121.9752, 4.621_741),
    (147.7274, -396.3042, 121.9753, 4.881_825),
    (139.9446, -396.7277, 121.9753, 4.854_771),
    (149.3754, -395.7497, 121.9753, 4.568_416),
];

/// The twelve staging spots `(x, y, z, facing)` the spectators are summoned at before filing down to
/// their [`STADIUM_SPECTATOR_SEATS`] (two clusters, above each balcony). upstream:
/// `aSpectatorsSpawnLocs`.
#[expect(
    clippy::approx_constant,
    reason = "DB spawn orientations, not approximations of PI fractions"
)]
const STADIUM_SPECTATOR_SPAWNS: [(f32, f32, f32, f32); 12] = [
    (163.3209, -340.9818, 111.0216, 4.818_223),
    (164.2471, -339.0313, 111.0368, 1.413_717),
    (161.124, -339.5178, 111.0381, 3.001_966),
    (162.5045, -337.8101, 111.0367, 4.136_43),
    (160.9896, -337.7715, 111.0368, 1.117_011),
    (161.8347, -335.7923, 111.0352, 2.286_381),
    (113.9726, -366.0805, 116.9195, 6.252_025),
    (112.7245, -368.9635, 116.9307, 4.677_482),
    (110.5757, -368.2123, 116.9278, 4.310_963),
    (109.3343, -366.4785, 116.9261, 2.740_167),
    (110.1331, -363.9824, 116.9272, 0.523_598_8),
    (111.9971, -363.0948, 116.929, 5.951_573),
];
/// The (inert, time-irrelevant) arrival point id reported when a spectator reaches its seat.
const POINT_SPECTATOR_SEAT: u32 = 101;

/// Builds the world position of a stadium spectator seat `(x, y, z, facing)` (BRS is map 229).
fn spectator_seat(point: (f32, f32, f32, f32)) -> Position {
    Position {
        map: 229,
        zone: 0,
        x: point.0,
        y: point.1,
        z: point.2,
        orientation: point.3,
    }
}

/// The seven trash waves (`0` = an empty slot). upstream: `aStadiumEventNpcs`.
const STADIUM_WAVES: [[u32; 5]; 7] = [
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        0,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        0,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        NPC_BLACKHAND_HANDLER,
        0,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        NPC_BLACKHAND_HANDLER,
        0,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        NPC_BLACKHAND_HANDLER,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        NPC_CHROMATIC_DRAGON,
        NPC_BLACKHAND_HANDLER,
    ],
    [
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_WHELP,
        NPC_CHROMATIC_DRAGON,
        NPC_CHROMATIC_DRAGON,
        NPC_BLACKHAND_HANDLER,
    ],
];

/// Lord Victor Nefarius's arena commentary (started at the intro, resumed after the waves on
/// `SAY_NEFARIUS_LOSE1`, and on Gyth's fall at `SAY_NEFARIUS_VICTORY`). The speakerless markers arm
/// the wave timer / Gyth prep / completion. upstream: `aStadiumDialogue`.
const STADIUM_DIALOGUE: [DialogueStep; 8] = [
    DialogueStep {
        text: SAY_NEFARIUS_INTRO_1,
        speaker: NPC_LORD_VICTOR_NEFARIUS,
        timer_ms: 7_000,
    },
    DialogueStep {
        text: SAY_NEFARIUS_INTRO_2,
        speaker: NPC_LORD_VICTOR_NEFARIUS,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: NPC_BLACKHAND_HANDLER.cast_signed(),
        speaker: 0,
        timer_ms: 0,
    },
    DialogueStep {
        text: SAY_NEFARIUS_LOSE1,
        speaker: NPC_LORD_VICTOR_NEFARIUS,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: SAY_REND_ATTACK,
        speaker: NPC_REND_BLACKHAND,
        timer_ms: 2_000,
    },
    DialogueStep {
        text: SAY_NEFARIUS_WARCHIEF,
        speaker: NPC_LORD_VICTOR_NEFARIUS,
        timer_ms: 0,
    },
    DialogueStep {
        text: SAY_NEFARIUS_VICTORY,
        speaker: NPC_LORD_VICTOR_NEFARIUS,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: NPC_REND_BLACKHAND.cast_signed(),
        speaker: 0,
        timer_ms: 0,
    },
];

// ── The Beast's lair (The Furnace, areatriggers 2066/2067) ──────────────────────────────────────
// upstream: instance_blackrock_spire.cpp — the `AREATRIGGER_BEAST_INTRO`/`_AGGRO` arms of
// `AreaTrigger_at_blackrock_spire`.

/// The Furnace triggers: the entry (2067) plays the fleeing-elites intro; the exit toward the dark
/// chamber (2066) sends The Beast out of his lair onto his patrol. upstream:
/// `AREATRIGGER_BEAST_AGGRO` / `AREATRIGGER_BEAST_INTRO`.
const AREATRIGGER_BEAST_AGGRO: u32 = 2_066;
const AREATRIGGER_BEAST_INTRO: u32 = 2_067;
/// upstream: `NPC_THE_BEAST`.
const NPC_THE_BEAST: u32 = 10_430;
/// Finkle Einhorn, the gnome who pops out of The Beast's corpse once it is skinned/looted away.
/// upstream: `SPELL_FINKLE_IS_EINHORN` 16710 (effect 41 `SUMMON_WILD`, misc value 10776).
const NPC_FINKLE_EINHORN: u32 = 10_776;
/// Where the three fleeing Blackhand Elites appear, each running its own
/// `creature_movement_template` path (10317 / 0-2, three points each) — flavor: The Beast cuts
/// them down. upstream: `aBeastLocs`.
const BEAST_INTRO_LOCS: [Position; 3] = [
    Position {
        map: 229,
        zone: 0,
        x: 98.09,
        y: -563.45,
        z: 109.86,
        orientation: 2.37,
    },
    Position {
        map: 229,
        zone: 0,
        x: 99.81,
        y: -561.47,
        z: 109.24,
        orientation: 2.43,
    },
    Position {
        map: 229,
        zone: 0,
        x: 96.92,
        y: -560.98,
        z: 110.18,
        orientation: 2.43,
    },
];
/// The map-script → Beast cue to leave the lair (an in-module notify id; no map-side verb starts a
/// stored creature's template patrol, so the walk rides [`TheBeastAi::on_notify`]). upstream: the
/// `AREATRIGGER_BEAST_AGGRO` arm's `pBeast->GetMotionMaster()->MoveWaypoint(0)`.
const EVENT_BEAST_LEAVE_LAIR: u32 = 2;

/// The Beast (10430, no `ScriptName`). His combat kit stays `EventAI` (`creature_ai_scripts`); this
/// entry-bound native AI carries only the instance cue that sends him out of his lair onto his
/// `creature_movement_template` patrol (path 0, 13 points) when a player crosses areatrigger 2066.
/// upstream: `instance_blackrock_spire.cpp` `AreaTrigger_at_blackrock_spire`
/// (`AREATRIGGER_BEAST_AGGRO` → `pBeast->GetMotionMaster()->MoveWaypoint(0)`).
#[derive(Default)]
pub struct TheBeastAi;

impl CreatureScript for TheBeastAi {
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_BEAST_LEAVE_LAIR {
            ctx.walk_movement_template();
        }
    }
}

/// upstream: `instance_blackrock_spire` (`InstanceData` for map 229). Its encounter slots are saved
/// with the lockout ([`MapScript::persisted_state`]).
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent one-shot latches, each mirroring one of upstream's instance members"
)]
pub struct InstanceBlackrockSpire {
    /// Per-slot encounter state (index = type). upstream: `m_auiEncounter`.
    encounter: [u32; BRS_MAX_ENCOUNTER],
    /// Lord Victor Nefarius's arena commentary. upstream: the instance's `DialogueHelper`.
    dialogue: DialogueHelper,
    /// The summoned arena actors. upstream: `m_npcEntryGuidStore[NPC_LORD_VICTOR_NEFARIUS/…]`.
    nefarius: Option<ObjectGuid>,
    rend: Option<ObjectGuid>,
    /// The summoned Gyth, despawned by the FAIL arm if the wipe happens on him. upstream:
    /// `m_npcEntryGuidStore[NPC_GYTH]`.
    gyth: Option<ObjectGuid>,
    /// The summoned arena spectators, tracked so the event's end can despawn them. upstream:
    /// `m_lStadiumSpectatorsGUIDList`.
    stadium_spectators: Vec<ObjectGuid>,
    /// Counts down between arena waves / to Gyth (0 = idle). upstream: `m_uiStadiumEventTimer`.
    stadium_timer: u32,
    /// Which wave is next (`MAX_STADIUM_WAVES` → the lose taunt, beyond → Gyth). upstream:
    /// `m_uiStadiumWaves`.
    stadium_waves: u8,
    /// Living arena mobs; the next wave (or Gyth) comes when it empties. upstream:
    /// `m_uiStadiumMobsAlive`.
    stadium_mobs_alive: u32,
    /// Every garrison mob captured at spawn (guid + position), sorted into rooms when the event
    /// starts. upstream: `m_lRoomEventMobGUIDList`.
    room_mobs: Vec<(ObjectGuid, Position)>,
    /// The garrison mobs assigned to each room, by rune index. upstream: `m_alRoomEventMobGUIDSorted`.
    room_rune_mobs: [Vec<ObjectGuid>; MAX_ROOMS],
    /// Which room runes have already been lit (so each opens once). upstream: clearing
    /// `m_aRoomRuneGuid[i]`.
    rune_lit: [bool; MAX_ROOMS],
    /// Counts down between Solakar Flamewreath waves (0 = idle). upstream: `m_uiFlamewreathEventTimer`.
    flamewreath_timer: u32,
    /// Which Flamewreath wave is next (`MAX_FLAMEWREATH_WAVES` → Solakar). upstream:
    /// `m_uiFlamewreathWaveCount`.
    flamewreath_wave: u8,
    /// Whether the first wave's opening line is still owed to its first Hatcher to land. The
    /// summons load off-task, so the line waits for the creature. upstream: the wave-0
    /// `DoScriptText(SAY_ROOKERY_EVENT_START, pSummoned)`.
    rookery_start_line_owed: bool,
    /// Pyroguard Emberseer (the altar has him cast his growth aura). upstream:
    /// `m_npcEntryGuidStore[EMBERSEER]`.
    emberseer: Option<ObjectGuid>,
    /// His captors, freed when the altar fires and respawned on a wipe. upstream:
    /// `m_lIncarceratorGUIDList`.
    incarcerators: Vec<ObjectGuid>,
    /// Counts down between the Dragonspine door's brazier steps (0 = idle). upstream:
    /// `m_uiDragonspineDoorTimer`.
    dragonspine_timer: u32,
    /// Which brazier-pair / door step comes next. upstream: `m_uiDragonspineGoCount`.
    dragonspine_go_count: u8,
    /// Whether the Seal of Ascension has already opened the upper door, so it opens once. upstream:
    /// `m_bUpperDoorOpened`.
    upper_door_opened: bool,
    /// The Beast, cued out of his lair by areatrigger 2066. upstream:
    /// `m_npcEntryGuidStore[NPC_THE_BEAST]`.
    the_beast: Option<ObjectGuid>,
    /// Whether the fleeing-elites intro has played (once per instance). upstream: `m_bBeastIntroDone`.
    beast_intro_done: bool,
    /// Whether The Beast has already left his lair (his patrol starts once). upstream:
    /// `m_bBeastOutOfLair`.
    beast_out_of_lair: bool,
    /// Door effects queued for the map. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl Default for InstanceBlackrockSpire {
    fn default() -> Self {
        InstanceBlackrockSpire {
            encounter: [ENCOUNTER_NOT_STARTED; BRS_MAX_ENCOUNTER],
            dialogue: DialogueHelper::new(&STADIUM_DIALOGUE),
            nefarius: None,
            rend: None,
            gyth: None,
            stadium_spectators: Vec::new(),
            stadium_timer: 0,
            stadium_waves: 0,
            stadium_mobs_alive: 0,
            room_mobs: Vec::new(),
            room_rune_mobs: std::array::from_fn(|_| Vec::new()),
            rune_lit: [false; MAX_ROOMS],
            flamewreath_timer: 0,
            flamewreath_wave: 0,
            rookery_start_line_owed: false,
            dragonspine_timer: 0,
            dragonspine_go_count: 0,
            upper_door_opened: false,
            emberseer: None,
            incarcerators: Vec::new(),
            the_beast: None,
            beast_intro_done: false,
            beast_out_of_lair: false,
            pending: Vec::new(),
        }
    }
}

impl InstanceBlackrockSpire {
    fn slot(&self, kind: u32) -> u32 {
        usize::try_from(kind)
            .ok()
            .and_then(|i| self.encounter.get(i).copied())
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = usize::try_from(kind)
            .ok()
            .and_then(|i| self.encounter.get_mut(i))
        {
            *slot = value;
        }
    }

    /// Plays an arena dialogue step: Nefarius's / Rend's line (by stored guid — both are summoned),
    /// then the marker side-effect that drives the wave timer / Gyth prep / completion. upstream:
    /// `DoNextDialogueStep` + `JustDidDialogueStep`.
    fn handle_dialogue_step(&mut self, step: DialogueStep) {
        if step.speaker == NPC_LORD_VICTOR_NEFARIUS
            && let Some(nefarius) = self.nefarius
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: nefarius,
                text_id: step.text,
            });
        } else if step.speaker == NPC_REND_BLACKHAND
            && let Some(rend) = self.rend
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: rend,
                text_id: step.text,
            });
        }
        if step.text == NPC_BLACKHAND_HANDLER.cast_signed() {
            // The intro is over — start the first wave. upstream: the HANDLER marker arming the timer.
            //
            // Rend turns from the balcony rail to face the arena floor as the show opens — the
            // orientation of Nefarius's own announce spot, not of Rend's. upstream:
            // `pRend->SetFacingTo(aStadiumLocs[5].o)`.
            if let Some(rend) = self.rend {
                self.pending.push(MapEffect::SetCreatureFacing {
                    guid: rend,
                    orientation: STADIUM_NEFARIUS_MOVE.orientation,
                });
            }
            // Nefarius steps to his balcony announce spot for the show. upstream:
            // `pNefarius->MovePoint(0, aStadiumLocs[5])`.
            if let Some(nefarius) = self.nefarius {
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid: nefarius,
                    x: STADIUM_NEFARIUS_MOVE.x,
                    y: STADIUM_NEFARIUS_MOVE.y,
                    z: STADIUM_NEFARIUS_MOVE.z,
                    point_id: POINT_STADIUM,
                });
            }
            // Summon the twelve spectators at their staging spots; each reports in via `on_map_summon`,
            // which files it down to its seat (and stores it so the event's end can despawn it). A
            // passive (`REACT_DEFENSIVE`) crowd that never engages. upstream: the `aStadiumSpectators`
            // summon loop + `MovePoint(aSpectatorsTargetLocs)` + `SetReactState(REACT_DEFENSIVE)`.
            for (&entry, &spawn) in STADIUM_SPECTATORS
                .iter()
                .zip(STADIUM_SPECTATOR_SPAWNS.iter())
            {
                self.pending.push(MapEffect::SummonReactiveActor {
                    entry,
                    position: spectator_seat(spawn),
                    despawn_ms: 0,
                    react_state: REACT_DEFENSIVE,
                });
            }
            self.stadium_timer = STADIUM_FIRST_WAVE_MS;
        } else if step.text == SAY_NEFARIUS_WARCHIEF {
            // The trash is cleared — prepare Gyth. upstream: the WARCHIEF marker arming the 30 s timer.
            //
            // Rend strides to the Gyth-prep spot and is despawned 5 s later, while Nefarius resumes his
            // balcony pacing. Decorative repositioning between waves — Gyth still rides in on the prep
            // timer. upstream: `pRend->ForcedDespawn(5000)` + `SetWalk(false)` +
            // `MovePoint(aStadiumLocs[6])` + `pNefarius->MoveWaypoint(0)`.
            if let Some(rend) = self.rend {
                self.pending.push(MapEffect::SetCreatureWalk {
                    guid: rend,
                    walk: false,
                });
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid: rend,
                    x: STADIUM_REND_PREP.x,
                    y: STADIUM_REND_PREP.y,
                    z: STADIUM_REND_PREP.z,
                    point_id: POINT_REND_PREP,
                });
                self.pending.push(MapEffect::DespawnCreatureAfter {
                    guid: rend,
                    delay_ms: STADIUM_REND_DESPAWN_MS,
                });
            }
            if let Some(nefarius) = self.nefarius {
                self.pending
                    .push(MapEffect::CreatureMoveWaypoint { guid: nefarius });
            }
            self.stadium_timer = STADIUM_GYTH_PREP_MS;
        } else if step.text == SAY_NEFARIUS_VICTORY {
            self.set_data(TYPE_STADIUM, ENCOUNTER_DONE);
        } else if step.text == NPC_REND_BLACKHAND.cast_signed() {
            // The outro: five seconds after conceding victory, Nefarius quits the balcony — he
            // walks to the exit Rend used and despawns five seconds on. upstream:
            // `JustDidDialogueStep(NPC_REND_BLACKHAND)` → `pNefarius->ForcedDespawn(5000)` +
            // `MovePoint(0, aStadiumLocs[6])`.
            if let Some(nefarius) = self.nefarius {
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid: nefarius,
                    x: STADIUM_REND_PREP.x,
                    y: STADIUM_REND_PREP.y,
                    z: STADIUM_REND_PREP.z,
                    point_id: POINT_STADIUM,
                });
                self.pending.push(MapEffect::DespawnCreatureAfter {
                    guid: nefarius,
                    delay_ms: STADIUM_REND_DESPAWN_MS,
                });
            }
        }
    }

    /// On each arena-trash kill, Nefarius and Rend each independently jeer the raid with a 5 %
    /// chance — a random taunt by stored guid (both are summoned for the event). upstream: the
    /// `OnCreatureDeath` `urand(0, 100) < 5` taunt rolls.
    fn roll_stadium_taunts(&mut self) {
        if urand(0, 100) < 5
            && let Some(nefarius) = self.nefarius
            && let Some(&text_id) = NEFARIUS_TAUNTS.choose(&mut rand::rng())
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: nefarius,
                text_id,
            });
        }
        if urand(0, 100) < 5
            && let Some(rend) = self.rend
            && let Some(&text_id) = REND_TAUNTS.choose(&mut rand::rng())
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: rend,
                text_id,
            });
        }
    }

    /// Despawns the arena spectator crowd (the event has ended or wiped). upstream: the
    /// `m_lStadiumSpectatorsGUIDList` `ForcedDespawn` loop on complete / fail.
    fn despawn_spectators(&mut self) {
        for guid in self.stadium_spectators.drain(..) {
            self.pending.push(MapEffect::ForcedDespawnCreature(guid));
        }
    }

    /// Sends the next arena wave, or — once the trash is gone — Gyth. upstream:
    /// `DoSendNextStadiumWave`.
    fn do_send_next_stadium_wave(&mut self) {
        match self.stadium_waves.cmp(&MAX_STADIUM_WAVES) {
            std::cmp::Ordering::Less => {
                if let Some(wave) = STADIUM_WAVES.get(self.stadium_waves as usize) {
                    for &entry in wave.iter().filter(|&&mob| mob != 0) {
                        // Each mob drops at a scattered point behind the east wall (x clamped —
                        // the half-circle trick); `on_creature_create` then walks it to the arena
                        // center. upstream: `GetRandomPoint(aStadiumLocs[0], 7.0f)` + `std::min`.
                        let jitter = || {
                            rand::rng().random_range(-STADIUM_SPAWN_SCATTER..STADIUM_SPAWN_SCATTER)
                        };
                        self.pending.push(MapEffect::SummonCreatureAt {
                            entry,
                            position: Position {
                                x: (STADIUM_WAVE_SPAWN.x + jitter()).min(STADIUM_WAVE_SPAWN.x),
                                y: STADIUM_WAVE_SPAWN.y + jitter(),
                                ..STADIUM_WAVE_SPAWN
                            },
                            despawn_ms: 0,
                        });
                        self.stadium_mobs_alive += 1;
                    }
                }
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_GYTH_COMBAT_DOOR));
            }
            std::cmp::Ordering::Equal => {
                // All trash cleared: Nefarius concedes and Rend takes the field. upstream: the
                // `m_uiStadiumWaves == MAX` branch → `StartNextDialogueText(SAY_NEFARIUS_LOSE1)`.
                if let Some(step) = self.dialogue.start(SAY_NEFARIUS_LOSE1) {
                    self.handle_dialogue_step(step);
                }
            }
            std::cmp::Ordering::Greater => {
                // Send Gyth (Rend rides him in; Rend re-enters at 11% via `GythAi`). upstream: the Gyth
                // summon — two "mobs" (Gyth + the later Rend) gate the victory.
                //
                // Nefarius drops his pacing and returns to his announce spot for the main event
                // (the point move replaces the waypoint patrol, upstream's `MoveIdle()` +
                // `MovePoint(0, aStadiumLocs[5])`).
                if let Some(nefarius) = self.nefarius {
                    self.pending.push(MapEffect::CreatureMoveToPoint {
                        guid: nefarius,
                        x: STADIUM_NEFARIUS_MOVE.x,
                        y: STADIUM_NEFARIUS_MOVE.y,
                        z: STADIUM_NEFARIUS_MOVE.z,
                        point_id: POINT_STADIUM,
                    });
                }
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry: NPC_GYTH,
                    position: STADIUM_GYTH_SPAWN,
                    despawn_ms: 0,
                });
                self.stadium_mobs_alive = 2;
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_GYTH_COMBAT_DOOR));
            }
        }
        self.stadium_waves += 1;
        // The timer drives the trash waves; it stops once they are all out (the wave/Gyth chain then
        // runs off creature deaths). upstream: the `m_uiStadiumWaves >= MAX` timer stop.
        self.stadium_timer = if self.stadium_waves >= MAX_STADIUM_WAVES {
            0
        } else {
            STADIUM_WAVE_INTERVAL_MS
        };
    }

    /// Sorts the captured garrison mobs into their rooms by proximity to each rune and starts the
    /// event (once). upstream: `DoSortRoomEventMobs`.
    fn do_sort_room_event_mobs(&mut self) {
        if self.slot(TYPE_ROOM_EVENT) != ENCOUNTER_NOT_STARTED {
            return;
        }
        let mobs = std::mem::take(&mut self.room_mobs);
        for (room, &(rx, ry)) in ROOM_RUNE_POSITIONS.iter().enumerate() {
            let assigned: Vec<ObjectGuid> = mobs
                .iter()
                .filter(|(_, pos)| {
                    let (dx, dy) = (pos.x - rx, pos.y - ry);
                    dx * dx + dy * dy <= ROOM_SORT_RADIUS * ROOM_SORT_RADIUS
                })
                .map(|&(guid, _)| guid)
                .collect();
            if let Some(list) = self.room_rune_mobs.get_mut(room) {
                *list = assigned;
            }
        }
        self.set_data(TYPE_ROOM_EVENT, ENCOUNTER_IN_PROGRESS);
    }

    /// Drops a slain garrison mob from its room; clearing a room lights its rune, and clearing every
    /// room completes the event (opening Emberseer's door). upstream: the `OnCreatureDeath` room arm.
    fn room_mob_killed(&mut self, guid: ObjectGuid) {
        for list in &mut self.room_rune_mobs {
            list.retain(|&g| g != guid);
        }
        let mut rooms_left = 0;
        for room in 0..MAX_ROOMS {
            if self.rune_lit.get(room).copied().unwrap_or(true) {
                continue; // already lit (or out of range — never happens)
            }
            if self.room_rune_mobs.get(room).is_none_or(Vec::is_empty) {
                if let Some(&entry) = ROOM_RUNE_ENTRIES.get(room) {
                    self.pending.push(MapEffect::UseDoorOrButton(entry));
                }
                if let Some(lit) = self.rune_lit.get_mut(room) {
                    *lit = true;
                }
            } else {
                rooms_left += 1;
            }
        }
        if rooms_left == 0 {
            self.set_data(TYPE_ROOM_EVENT, ENCOUNTER_DONE);
        }
    }

    /// Sends the next Solakar Flamewreath wave — two Rookery adds for the first six waves, then
    /// Solakar himself. upstream: `DoSendNextFlamewreathWave`.
    fn do_send_next_flamewreath_wave(&mut self) {
        if self.flamewreath_wave < MAX_FLAMEWREATH_WAVES {
            for _ in 0..2 {
                // The first wave is all Hatchers; later waves roll Hatcher or Guardian. upstream: the
                // `urand(0, 1) && m_uiFlamewreathWaveCount ? GUARDIAN : HATCHER`.
                let entry = if self.flamewreath_wave > 0 && rand::rng().random_bool(0.5) {
                    NPC_ROOKERY_GUARDIAN
                } else {
                    NPC_ROOKERY_HATCHER
                };
                let jitter = || rand::rng().random_range(-2.5..2.5);
                // upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 300000`.
                self.pending.push(MapEffect::SummonCreatureAtOocOrDead {
                    entry,
                    position: Position {
                        x: ROOKERY_EVENT_SPAWN.x + jitter(),
                        y: ROOKERY_EVENT_SPAWN.y + jitter(),
                        ..ROOKERY_EVENT_SPAWN
                    },
                    despawn_ms: ROOKERY_ADD_DESPAWN_MS,
                });
            }
            // The first wave opens the event with a line from one of its Hatchers, spoken once one
            // stands on the map (`on_creature_create`). upstream: `if (pSummoned &&
            // m_uiFlamewreathWaveCount == 0) DoScriptText(SAY_ROOKERY_EVENT_START, pSummoned)`.
            self.rookery_start_line_owed = self.flamewreath_wave == 0;
            self.flamewreath_timer = if self.flamewreath_wave < FLAMEWREATH_LATE_WAVE {
                FLAMEWREATH_WAVE_EARLY_MS
            } else {
                FLAMEWREATH_WAVE_LATE_MS
            };
            self.flamewreath_wave += 1;
        } else {
            // The waves are spent: Solakar Flamewreath takes the field. upstream: the `else` summon +
            // `SetData(TYPE_FLAMEWREATH, SPECIAL)`.
            // upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, HOUR * IN_MILLISECONDS`.
            self.pending.push(MapEffect::SummonCreatureAtOocOrDead {
                entry: NPC_SOLAKAR_FLAMEWREATH,
                position: ROOKERY_EVENT_SPAWN,
                despawn_ms: SOLAKAR_DESPAWN_MS,
            });
            self.set_data(TYPE_FLAMEWREATH, ENCOUNTER_SPECIAL);
            self.flamewreath_timer = 0;
        }
    }

    /// Plays the Furnace intro: three Blackhand Elites appear at the lair mouth and flee down their
    /// `creature_movement_template` paths 0/1/2 (dead-despawn summons, like upstream's
    /// `TEMPSPAWN_DEAD_DESPAWN` — The Beast cuts them down; flavor). Requires The Beast, whom the
    /// upstream summons hang off, and plays once. upstream: the shared intro body of the
    /// `AREATRIGGER_BEAST_INTRO` / `AREATRIGGER_BEAST_AGGRO` arms
    /// (`pBeast->SummonCreature(NPC_BLACKHAND_ELITE, aBeastLocs[i], …)` +
    /// `pTemp->GetMotionMaster()->MoveWaypoint(i)`).
    fn do_beast_intro(&mut self) {
        let Some(beast) = self.the_beast else {
            return;
        };
        for (path_id, position) in (0_u32..).zip(BEAST_INTRO_LOCS) {
            // Made through The Beast: he is each elite's spawner.
            self.pending.push(MapEffect::SummonCreatureOnPath {
                entry: NPC_BLACKHAND_ELITE,
                position,
                despawn_ms: 0,
                path_id,
                run: false,
                remove_npc_flags: 0,
                summoner: beast,
            });
        }
        self.beast_intro_done = true;
    }
}

impl MapScript for InstanceBlackrockSpire {
    // The per-slot dispatcher grows by an arm per ported sub-event (room / Emberseer / Stadium).
    #[expect(clippy::too_many_lines)]
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            // The Hall of Binding room event (clearing the seven Blackhand-garrison rooms) opens the
            // door to Emberseer when it completes.
            TYPE_ROOM_EVENT => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_EMBERSEER_IN));
                }
                self.store_slot(kind, value);
            }
            // Emberseer: the altar (SPECIAL) frees the Incarcerators and starts his growth; an
            // Incarcerator pull (IN_PROGRESS) seals the combat door; his death (DONE) reopens it,
            // opens his exit, and lights the binding runes; a wipe (FAIL) reopens it, respawns the
            // Incarcerators immune, resets the runes, and stops the growth. upstream: the
            // `TYPE_EMBERSEER` arm + `DoProcessEmberseerEvent` / `DoUseEmberseerRunes`. The combat door
            // is forced (no auto-reset) so it holds through the fight.
            TYPE_EMBERSEER => {
                if self.slot(kind) == value {
                    return;
                }
                self.store_slot(kind, value);
                match value {
                    ENCOUNTER_SPECIAL => {
                        // The altar fires: free the captors and begin the growth. upstream:
                        // `DoProcessEmberseerEvent`.
                        let frees: Vec<MapEffect> = self
                            .incarcerators
                            .iter()
                            .map(|&guid| MapEffect::SetCreatureUnitFlag {
                                guid,
                                flag: EMBERSEER_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC,
                                on: false,
                            })
                            .collect();
                        self.pending.extend(frees);
                        self.pending.push(MapEffect::MonsterScriptText {
                            entry: NPC_PYROGUARD_EMBERSEER,
                            text_id: EMOTE_EMBERSEER_BEGIN,
                        });
                        // He starts growing: the aura's pulses grow him and tell his AI.
                        if let Some(emberseer) = self.emberseer {
                            self.pending.push(MapEffect::CreatureCastSpellTriggered {
                                caster: emberseer,
                                target: emberseer,
                                spell: SPELL_EMBERSEER_GROWING,
                            });
                        }
                    }
                    ENCOUNTER_IN_PROGRESS => self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_DOORS,
                        open: false,
                    }),
                    ENCOUNTER_DONE => {
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_DOORS,
                            open: true,
                        });
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_EMBERSEER_OUT));
                        for rune in EMBERSEER_RUNE_ENTRIES {
                            self.pending.push(MapEffect::UseDoorOrButton(rune));
                        }
                    }
                    ENCOUNTER_FAIL => {
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_DOORS,
                            open: true,
                        });
                        for &inc in &self.incarcerators {
                            self.pending.push(MapEffect::RespawnCreature(inc));
                            self.pending.push(MapEffect::SetCreatureUnitFlag {
                                guid: inc,
                                flag: EMBERSEER_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC,
                                on: true,
                            });
                        }
                        for rune in EMBERSEER_RUNE_ENTRIES {
                            self.pending.push(MapEffect::SetDoorOpen {
                                entry: rune,
                                open: false,
                            });
                        }
                    }
                    _ => {}
                }
            }
            // The Stadium (Gyth/Rend) arena event: seal the combat door on the pull, reopen + open the
            // exit on completion, and on a wipe reopen + despawn the announcers and reset the waves.
            // upstream: the `TYPE_STADIUM` arm (the dialogue starts when Nefarius is summoned, in
            // `on_creature_create`; the spectator crowd is a cosmetic follow-up).
            TYPE_STADIUM => {
                if self.slot(kind) == value {
                    return;
                }
                self.store_slot(kind, value);
                match value {
                    ENCOUNTER_IN_PROGRESS => self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_GYTH_ENTRY_DOOR,
                        open: false,
                    }),
                    ENCOUNTER_DONE => {
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_GYTH_ENTRY_DOOR,
                            open: true,
                        });
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_GYTH_EXIT_DOOR));
                        // The show is over — the crowd files out. upstream: the complete arm's
                        // spectator `ForcedDespawn` loop.
                        self.despawn_spectators();
                    }
                    ENCOUNTER_FAIL => {
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_GYTH_ENTRY_DOOR,
                            open: true,
                        });
                        // Nefarius, Rend, and a live Gyth all leave on a wipe (the wave mobs
                        // despawn themselves in `on_creature_evade`). upstream: the FAIL arm's
                        // three `ForcedDespawn`s from storage.
                        for actor in [self.nefarius, self.rend, self.gyth].into_iter().flatten() {
                            self.pending.push(MapEffect::ForcedDespawnCreature(actor));
                        }
                        self.despawn_spectators();
                        self.dialogue.disable();
                        self.stadium_timer = 0;
                        self.stadium_waves = 0;
                        self.stadium_mobs_alive = 0;
                    }
                    _ => {}
                }
            }
            // The Solakar Flamewreath wave event: the brazier (IN_PROGRESS) arms the wave clock; a
            // wipe (FAIL) stops it. upstream: `StartflamewreathEventIfCan` + the `TYPE_FLAMEWREATH`
            // FAIL reset. (The SPECIAL the wave runner sets when Solakar appears, and his DONE, just
            // store.)
            TYPE_FLAMEWREATH => {
                self.store_slot(kind, value);
                match value {
                    ENCOUNTER_IN_PROGRESS => {
                        self.flamewreath_timer = 1;
                        self.flamewreath_wave = 0;
                    }
                    ENCOUNTER_FAIL => {
                        self.flamewreath_timer = 0;
                        self.flamewreath_wave = 0;
                    }
                    _ => {}
                }
            }
            // The Seal of Ascension, carried across the entrance trigger, opens the door to the
            // upper spire: six braziers flare in pairs, then the Dragonspine door. Runs once
            // (guarded by `upper_door_opened`); the timer is driven in `update`. upstream:
            // `DoOpenUpperDoorIfCan`.
            TYPE_DRAGONSPINE_DOOR => {
                if !self.upper_door_opened {
                    self.upper_door_opened = true;
                    self.dragonspine_timer = 100;
                    self.dragonspine_go_count = 0;
                }
            }
            _ => self.store_slot(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // Gyth's `map_select_guid(NPC_LORD_VICTOR_NEFARIUS)` reaches the announcer for his 50 % buff.
        match kind {
            NPC_LORD_VICTOR_NEFARIUS => self.nefarius,
            _ => None,
        }
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // upstream: `AreaTrigger_at_blackrock_spire` — `if (!pPlayer->IsAlive() ||
        // pPlayer->IsGameMaster()) return false;` ahead of every arm.
        if !player.living_non_gm() {
            return;
        }
        // Entering Upper Blackrock Spire sorts the garrison mobs into their rooms and starts the
        // Hall-of-Binding event. upstream: the `AREATRIGGER_ENTER_UBRS` handler → `DoSortRoomEventMobs`.
        if trigger == AREATRIGGER_ENTER_UBRS {
            self.do_sort_room_event_mobs();
            return;
        }
        // Crossing into the arena summons Nefarius + Rend and starts the event (once). upstream: the
        // `AREATRIGGER_STADIUM` handler.
        if trigger == AREATRIGGER_STADIUM
            && self.slot(TYPE_STADIUM) != ENCOUNTER_IN_PROGRESS
            && self.slot(TYPE_STADIUM) != ENCOUNTER_DONE
        {
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_LORD_VICTOR_NEFARIUS,
                position: STADIUM_NEFARIUS_SPAWN,
                despawn_ms: 0,
            });
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_REND_BLACKHAND,
                position: STADIUM_REND_SPAWN,
                despawn_ms: 0,
            });
            self.set_data(TYPE_STADIUM, ENCOUNTER_IN_PROGRESS);
        }
        // Entering the Furnace plays the fleeing-elites intro (once). upstream: the
        // `AREATRIGGER_BEAST_INTRO` arm.
        if trigger == AREATRIGGER_BEAST_INTRO && !self.beast_intro_done {
            self.do_beast_intro();
        }
        // Crossing toward the dark chamber sends The Beast out of his lair onto his patrol (once),
        // playing the intro too if it was skipped. upstream: the `AREATRIGGER_BEAST_AGGRO` arm
        // (`pBeast->GetMotionMaster()->MoveWaypoint(0)` + the `!m_bBeastIntroDone` replay).
        if trigger == AREATRIGGER_BEAST_AGGRO
            && !self.beast_out_of_lair
            && let Some(beast) = self.the_beast
        {
            self.pending.push(MapEffect::NotifyCreature {
                target: beast,
                sender: beast,
                event: EVENT_BEAST_LEAVE_LAIR,
            });
            self.beast_out_of_lair = true;
            if !self.beast_intro_done {
                self.do_beast_intro();
            }
        }
    }

    fn on_map_summon(&mut self, entry: u32, guid: ObjectGuid) {
        // A summoned arena spectator reports in — file it down from its staging spot to the next seat
        // (seats are assigned in summon order) and track it so the event's end despawns it. Only the
        // crowd is summoned this way, so the entry filter is just belt-and-suspenders. upstream: the
        // per-summon `SetFacingTo(aSpectatorsTargetLocs[i].o)` + `MovePoint(aSpectatorsTargetLocs[i])`
        // + `m_lStadiumSpectatorsGUIDList.push_back`.
        if matches!(entry, NPC_BLACKHAND_VETERAN | NPC_BLACKHAND_ELITE) {
            if let Some(&seat) = STADIUM_SPECTATOR_SEATS.get(self.stadium_spectators.len()) {
                // The turn comes FIRST, at the staging spot, and it is the SEAT's orientation — so
                // the crowd is already facing the arena floor as it files down. upstream: the
                // `SetFacingTo` ahead of the `MovePoint`.
                self.pending.push(MapEffect::SetCreatureFacing {
                    guid,
                    orientation: seat.3,
                });
                // upstream: `pSpectator->SetWalk(false)` ahead of the `MovePoint`.
                self.pending
                    .push(MapEffect::SetCreatureWalk { guid, walk: false });
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid,
                    x: seat.0,
                    y: seat.1,
                    z: seat.2,
                    point_id: POINT_SPECTATOR_SEAT,
                });
            }
            self.stadium_spectators.push(guid);
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // Remember each room garrison mob (a static spawn) so the trigger can sort it by room.
        // upstream: OnCreatureCreate → `m_lRoomEventMobGUIDList`.
        if matches!(entry, NPC_BLACKHAND_SUMMONER | NPC_BLACKHAND_VETERAN)
            && self.slot(TYPE_ROOM_EVENT) == ENCOUNTER_NOT_STARTED
        {
            self.room_mobs.push((guid, position));
        }
        // Remember Emberseer (for the grow pulses) and his Incarcerators (held passive until the altar
        // frees them). upstream: OnCreatureCreate → the guid stores + the encage immune flags.
        // The first Rookery wave's Hatcher speaks the event's opening line as it lands.
        // upstream: `DoSendNextFlamewreathWave`'s wave-0 `DoScriptText(SAY_ROOKERY_EVENT_START)`.
        if entry == NPC_ROOKERY_HATCHER && self.rookery_start_line_owed {
            self.rookery_start_line_owed = false;
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid,
                text_id: SAY_ROOKERY_EVENT_START,
            });
        }
        match entry {
            NPC_PYROGUARD_EMBERSEER => self.emberseer = Some(guid),
            // upstream: the `NPC_THE_BEAST` guid-store arm of `OnCreatureCreate`.
            NPC_THE_BEAST => self.the_beast = Some(guid),
            NPC_BLACKHAND_INCARCERATOR => {
                self.incarcerators.push(guid);
                self.pending.push(MapEffect::SetCreatureUnitFlag {
                    guid,
                    flag: EMBERSEER_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC,
                    on: true,
                });
            }
            _ => {}
        }
        // Catch the summoned announcers (and Gyth) for the dialogue and the wave/victory tracking.
        // Nefarius turns hostile and opens the commentary; Rend is held immune to players. upstream:
        // the Stadium summons + `SetFactionTemporary` / `UNIT_FLAG_IMMUNE_TO_PLAYER`.
        if self.slot(TYPE_STADIUM) != ENCOUNTER_IN_PROGRESS {
            return;
        }
        match entry {
            NPC_LORD_VICTOR_NEFARIUS => {
                self.nefarius = Some(guid);
                self.pending.push(MapEffect::SetCreatureFactionTemporary {
                    guid,
                    faction: FACTION_BLACK_DRAGON,
                    flags: TEMPFACTION_NONE,
                });
                if let Some(step) = self.dialogue.start(SAY_NEFARIUS_INTRO_1) {
                    self.handle_dialogue_step(step);
                }
            }
            NPC_REND_BLACKHAND => {
                self.rend = Some(guid);
                // Only the *announcer* Rend (summoned by the trigger, before any wave) is held
                // player-immune; the combat Rend Gyth drops at 11 % must stay attackable.
                // upstream: the `SetFlag(UNIT_FLAG_IMMUNE_TO_PLAYER)` sits only on the
                // areatrigger's summon; the `SPELL_SUMMON_REND` copy is never flagged.
                if self.stadium_waves == 0 {
                    self.pending.push(MapEffect::SetCreatureUnitFlag {
                        guid,
                        flag: STADIUM_FLAG_IMMUNE_TO_PLAYER,
                        on: true,
                    });
                }
            }
            // Each summoned wave mob charges from the east wall to (a ±5 yd scatter around, x
            // clamped) the arena center, pulling it onto the raid holding the floor. upstream:
            // `DoSendNextStadiumWave` → `GetRandomPoint(aStadiumLocs[2], 5.0f)` + `std::min` +
            // `pTemp->MovePoint(0, …)`.
            NPC_CHROMATIC_WHELP | NPC_CHROMATIC_DRAGON | NPC_BLACKHAND_HANDLER => {
                let jitter =
                    || rand::rng().random_range(-STADIUM_CENTER_SCATTER..STADIUM_CENTER_SCATTER);
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid,
                    x: (STADIUM_CENTER.x + jitter()).min(STADIUM_CENTER.x),
                    y: STADIUM_CENTER.y + jitter(),
                    z: STADIUM_CENTER.z,
                    point_id: POINT_STADIUM,
                });
            }
            // Gyth rides straight to the center; his guid is kept so a wipe on him can clean the
            // arena. upstream: `pTemp->MovePoint(0, aStadiumLocs[2])` + the `NPC_GYTH` guid store.
            NPC_GYTH => {
                self.gyth = Some(guid);
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid,
                    x: STADIUM_CENTER.x,
                    y: STADIUM_CENTER.y,
                    z: STADIUM_CENTER.z,
                    point_id: POINT_STADIUM,
                });
            }
            _ => {}
        }
    }

    fn update(&mut self, diff: u32) {
        // Drive Nefarius's commentary. upstream: `DialogueUpdate`.
        if let Some(step) = self.dialogue.update(diff) {
            self.handle_dialogue_step(step);
        }
        // Drive the arena wave / Gyth-prep timer. upstream: the `m_uiStadiumEventTimer` arm of `Update`.
        if self.stadium_timer > 0 {
            if self.stadium_timer <= diff {
                self.stadium_timer = 0;
                self.do_send_next_stadium_wave();
            } else {
                self.stadium_timer -= diff;
            }
        }
        // Drive the Solakar Flamewreath waves. upstream: the `m_uiFlamewreathEventTimer` arm of `Update`.
        if self.flamewreath_timer > 0 {
            if self.flamewreath_timer <= diff {
                self.flamewreath_timer = 0;
                self.do_send_next_flamewreath_wave();
            } else {
                self.flamewreath_timer -= diff;
            }
        }
        // Drive the Seal-gate Dragonspine door: braziers 1&2, then 3&4, then 5&6 one second
        // apart, then the Dragonspine door itself. upstream: the `m_uiDragonspineDoorTimer` arm.
        if self.dragonspine_timer > 0 {
            if self.dragonspine_timer <= diff {
                match self.dragonspine_go_count {
                    0 => {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[0]));
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[1]));
                    }
                    1 => {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[2]));
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[3]));
                    }
                    2 => {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[4]));
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_BRAZIERS[5]));
                    }
                    _ => self
                        .pending
                        .push(MapEffect::UseDoorOrButton(GO_DRAGONSPINE)),
                }
                self.dragonspine_go_count += 1;
                self.dragonspine_timer = if self.dragonspine_go_count >= 4 {
                    0
                } else {
                    1_000
                };
            } else {
                self.dragonspine_timer -= diff;
            }
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, _guid: ObjectGuid) {
        // Engaging an Incarcerator seals Emberseer's combat door. upstream:
        // OnCreatureEnterCombat(NPC_BLACKHAND_INCARCERATOR) → `SetData(TYPE_EMBERSEER, IN_PROGRESS)`.
        if entry == NPC_BLACKHAND_INCARCERATOR {
            self.set_data(TYPE_EMBERSEER, ENCOUNTER_IN_PROGRESS);
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath — Solakar completes the Flamewreath slot; Drakkisath completes his
        // and opens the twin doors to the upper spire.
        match entry {
            NPC_SOLAKAR_FLAMEWREATH => self.set_data(TYPE_FLAMEWREATH, ENCOUNTER_DONE),
            // A garrison mob fell: clear it from its room (lighting the rune when the room empties).
            // upstream: the `NPC_BLACKHAND_SUMMONER`/`_VETERAN` `OnCreatureDeath` arm.
            NPC_BLACKHAND_SUMMONER | NPC_BLACKHAND_VETERAN
                if self.slot(TYPE_ROOM_EVENT) == ENCOUNTER_IN_PROGRESS =>
            {
                self.room_mob_killed(guid);
            }
            NPC_DRAKKISATH => {
                self.set_data(TYPE_DRAKKISATH, ENCOUNTER_DONE);
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_DRAKKISATH_DOOR_1));
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_DRAKKISATH_DOOR_2));
            }
            // Arena trash: a chance for the announcers to jeer, then clearing a whole wave sends the
            // next (or Gyth). upstream: the wave-mob taunt rolls + `--m_uiStadiumMobsAlive` →
            // `DoSendNextStadiumWave`.
            NPC_CHROMATIC_WHELP | NPC_CHROMATIC_DRAGON | NPC_BLACKHAND_HANDLER
                if self.slot(TYPE_STADIUM) == ENCOUNTER_IN_PROGRESS =>
            {
                self.roll_stadium_taunts();
                self.stadium_mobs_alive = self.stadium_mobs_alive.saturating_sub(1);
                if self.stadium_mobs_alive == 0 {
                    self.do_send_next_stadium_wave();
                }
            }
            // Gyth (and the Rend he drops) falling completes the arena. upstream: the GYTH/REND
            // `--m_uiStadiumMobsAlive` → `StartNextDialogueText(SAY_NEFARIUS_VICTORY)`.
            NPC_GYTH | NPC_REND_BLACKHAND if self.slot(TYPE_STADIUM) == ENCOUNTER_IN_PROGRESS => {
                self.stadium_mobs_alive = self.stadium_mobs_alive.saturating_sub(1);
                if self.stadium_mobs_alive == 0
                    && let Some(step) = self.dialogue.start(SAY_NEFARIUS_VICTORY)
                {
                    self.handle_dialogue_step(step);
                }
            }
            _ => {}
        }
    }

    fn on_creature_corpse_removed(&mut self, entry: u32, _guid: ObjectGuid, position: Position) {
        // The Beast's corpse decaying (after looting/skinning) pops Finkle Einhorn out where it
        // lay. Summoned directly rather than cast: upstream self-casts 16710 "Finkle is Einhorn"
        // (effect 41 SUMMON_WILD of 10776), but the casting corpse is already off the map here
        // and the cast effect guards on a living caster. upstream:
        // `instance_blackrock_spire::OnCreatureDespawn` (`SPELL_FINKLE_IS_EINHORN`).
        if entry == NPC_THE_BEAST {
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_FINKLE_EINHORN,
                position,
                despawn_ms: 0,
            });
        }
    }

    fn on_creature_evade(&mut self, entry: u32, guid: ObjectGuid) {
        // A wipe in the arena fails the event, and every evading arena summon despawns itself so
        // no leftovers layer over a retry. Gated on the event running — or already failed, for
        // the stragglers that evade after the first mob flipped it — the entry/state proxy for
        // upstream's `IsTemporarySummon` check (map 229 has no static spawns of these entries).
        // upstream: OnCreatureEvade(arena mob) → `SetData(TYPE_STADIUM, FAIL)` +
        // `pCreature->ForcedDespawn()`.
        if matches!(
            self.slot(TYPE_STADIUM),
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_FAIL
        ) && matches!(
            entry,
            NPC_CHROMATIC_WHELP
                | NPC_CHROMATIC_DRAGON
                | NPC_BLACKHAND_HANDLER
                | NPC_GYTH
                | NPC_REND_BLACKHAND
        ) {
            self.set_data(TYPE_STADIUM, ENCOUNTER_FAIL);
            self.pending.push(MapEffect::ForcedDespawnCreature(guid));
        }
        // A wipe during the Flamewreath waves (an add or Solakar evading while it runs) fails it,
        // stopping the wave clock. upstream: OnCreatureEvade(rookery mob / Solakar) → FAIL.
        if (self.flamewreath_timer > 0 || self.slot(TYPE_FLAMEWREATH) == ENCOUNTER_SPECIAL)
            && matches!(
                entry,
                NPC_ROOKERY_GUARDIAN | NPC_ROOKERY_HATCHER | NPC_SOLAKAR_FLAMEWREATH
            )
        {
            self.set_data(TYPE_FLAMEWREATH, ENCOUNTER_FAIL);
        }
        // An Incarcerator resetting fails the Emberseer event: Emberseer evades with them, which
        // strips his growing aura and resets his growth stacks, and his reaching home fails the
        // slot. The slot is failed here as well, so a missing Emberseer still re-arms the altar.
        // upstream: OnCreatureEvade(NPC_BLACKHAND_INCARCERATOR) → `pEmberseer->AI()->EnterEvadeMode()`
        // → `Reset` + `JustReachedHome` → `SetData(TYPE_EMBERSEER, FAIL)`.
        if entry == NPC_BLACKHAND_INCARCERATOR
            && !matches!(
                self.slot(TYPE_EMBERSEER),
                ENCOUNTER_NOT_STARTED | ENCOUNTER_DONE
            )
        {
            if let Some(emberseer) = self.emberseer {
                self.pending.push(MapEffect::EvadeCreature(emberseer));
            }
            self.set_data(TYPE_EMBERSEER, ENCOUNTER_FAIL);
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // A saved lockout's doors re-derive their state as their gameobjects spawn: the room-event
        // door stands open once the Hall of Binding is cleared, Emberseer's exit once he is dead, and
        // the arena's exit once the Stadium is won. `SetDoorOpen` (not `UseDoorOrButton`) because
        // upstream sets the state outright with no auto-reset. upstream: `OnObjectCreate`'s three
        // `GetData(...) == DONE` → `SetGoState(GO_STATE_ACTIVE)` arms.
        let slot = match entry {
            GO_EMBERSEER_IN => TYPE_ROOM_EVENT,
            GO_EMBERSEER_OUT => TYPE_EMBERSEER,
            GO_GYTH_EXIT_DOOR => TYPE_STADIUM,
            _ => return,
        };
        if self.slot(slot) == ENCOUNTER_DONE {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }

    fn persisted_state(&self) -> Option<Vec<u32>> {
        Some(self.encounter.to_vec())
    }

    fn restore_state(&mut self, slots: &[u32]) {
        for (slot, &value) in self.encounter.iter_mut().zip(slots) {
            *slot = value;
        }
        // `TYPE_EMBERSEER` = SPECIAL is this port's "the altar fired" marker, standing in for
        // upstream's Emberseer Growing aura, which a restart does not bring back. Restored as is, it
        // would refuse the altar for the rest of the lockout; it comes back NOT_STARTED, as
        // upstream's slot (never written SPECIAL) does. upstream: `instance_blackrock_spire::Load`
        // + `DoProcessEmberseerEvent`'s `HasAura(SPELL_EMBERSEER_GROWING)` gate.
        if self.slot(TYPE_EMBERSEER) == ENCOUNTER_SPECIAL {
            self.store_slot(TYPE_EMBERSEER, ENCOUNTER_NOT_STARTED);
        }
    }
}

/// `go_father_flame` (GO 175245): using the Rookery brazier arms the Solakar Flamewreath wave event
/// (unless it is already running/finished, or the wing boss Drakkisath is already dead). upstream:
/// `GOUse_go_father_flame` → `StartflamewreathEventIfCan`.
pub struct FatherFlameBrazier;

impl GoUseScript for FatherFlameBrazier {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let state = ctx.map_get_data(TYPE_FLAMEWREATH);
        if matches!(
            state,
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_SPECIAL | ENCOUNTER_DONE
        ) || ctx.map_get_data(TYPE_DRAKKISATH) == ENCOUNTER_DONE
        {
            return false;
        }
        ctx.map_set_data(TYPE_FLAMEWREATH, ENCOUNTER_IN_PROGRESS);
        false
    }
}

/// `event_spell_altar_emberseer` (`SEND_EVENT` 4884): using the Altar of Emberseer frees the
/// Blackhand Incarcerators and starts Pyroguard Emberseer growing (unless the event is already
/// running or done). upstream: `ProcessEventId_event_spell_altar_emberseer` → `DoProcessEmberseerEvent`.
pub struct AltarOfEmberseer;

impl EventScript for AltarOfEmberseer {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        if !matches!(
            ctx.map_get_data(TYPE_EMBERSEER),
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_SPECIAL | ENCOUNTER_DONE
        ) {
            ctx.map_set_data(TYPE_EMBERSEER, ENCOUNTER_SPECIAL);
        }
    }

    /// The native handler consumes event 4884, skipping its `dbscripts_on_event` row — otherwise
    /// the DB row `TEMP_SUMMON`s a duplicate Pyroguard Emberseer next to the caged one. upstream:
    /// `ProcessEventId_event_spell_altar_emberseer` returning `true` for a player source.
    fn suppresses_default(&self) -> bool {
        true
    }
}

/// The Seal-of-Ascension gate on the Upper Blackrock Spire entrance trigger (2046): a player
/// carrying the Seal of Ascension opens the door to the upper spire. Fires alongside the map
/// script's room-event sort on the same trigger. The instance's `TYPE_DRAGONSPINE_DOOR` handler
/// runs the once-only brazier/door sequence. upstream: `AreaTrigger_at_blackrock_spire` →
/// `DoOpenUpperDoorIfCan`.
pub struct UbrsSealDoor;

impl AreaTriggerScript for UbrsSealDoor {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: `if (!pPlayer->IsAlive() || pPlayer->IsGameMaster()) return false;`.
        if !ctx.is_alive(player) || ctx.is_gamemaster(player) {
            return false;
        }
        // The Seal is a key — checked, never consumed. upstream: `HasItemCount(SEAL, 1)`.
        if ctx.has_item_count(player, ITEM_SEAL_OF_ASCENSION, 1) {
            ctx.map_set_data(TYPE_DRAGONSPINE_DOOR, ENCOUNTER_IN_PROGRESS);
        }
        // upstream: `AreaTrigger_at_blackrock_spire` always returns `false`.
        false
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL, EventScript,
        MapEffect, MapScript,
    };

    use shared::ObjectGuid;

    use super::{
        AREATRIGGER_BEAST_AGGRO, AREATRIGGER_BEAST_INTRO, BEAST_INTRO_LOCS, EVENT_BEAST_LEAVE_LAIR,
        NPC_BLACKHAND_ELITE, NPC_FINKLE_EINHORN, NPC_THE_BEAST,
    };
    use super::{
        AREATRIGGER_ENTER_UBRS, AREATRIGGER_STADIUM, AltarOfEmberseer, EMBERSEER_RUNE_ENTRIES,
        GO_DOORS, GO_DRAKKISATH_DOOR_1, GO_DRAKKISATH_DOOR_2, GO_EMBERSEER_IN, GO_EMBERSEER_OUT,
        GO_GYTH_EXIT_DOOR, InstanceBlackrockSpire, NPC_BLACKHAND_INCARCERATOR,
        NPC_BLACKHAND_SUMMONER, NPC_CHROMATIC_WHELP, NPC_DRAKKISATH, NPC_GYTH,
        NPC_LORD_VICTOR_NEFARIUS, NPC_PYROGUARD_EMBERSEER, NPC_REND_BLACKHAND,
        NPC_ROOKERY_GUARDIAN, NPC_ROOKERY_HATCHER, NPC_SOLAKAR_FLAMEWREATH, REACT_DEFENSIVE,
        ROOM_RUNE_ENTRIES, ROOM_RUNE_POSITIONS, SPELL_EMBERSEER_GROWING, STADIUM_NEFARIUS_SPAWN,
        STADIUM_SPECTATORS, TYPE_DRAKKISATH, TYPE_EMBERSEER, TYPE_FLAMEWREATH, TYPE_ROOM_EVENT,
        TYPE_STADIUM,
    };
    use super::{
        DialogueStep, MAX_STADIUM_WAVES, NPC_BLACKHAND_HANDLER, NPC_BLACKHAND_VETERAN,
        NPC_CHROMATIC_DRAGON, POINT_REND_PREP, POINT_SPECTATOR_SEAT, POINT_STADIUM,
        SAY_NEFARIUS_WARCHIEF, STADIUM_CENTER, STADIUM_CENTER_SCATTER, STADIUM_GYTH_SPAWN,
        STADIUM_NEFARIUS_MOVE, STADIUM_REND_DESPAWN_MS, STADIUM_REND_PREP, STADIUM_REND_SPAWN,
        STADIUM_SPECTATOR_SEATS, STADIUM_WAVE_SPAWN,
    };
    use world_core::entities::Position;
    use world_core::scripts::ENCOUNTER_NOT_STARTED;

    /// A garrison mob at the given room's rune. upstream: a `m_lRoomEventMobGUIDList` spawn.
    fn room_mob_at(room: usize) -> Position {
        let &(x, y) = ROOM_RUNE_POSITIONS.get(room).expect("valid room index");
        Position {
            map: 229,
            zone: 0,
            x,
            y,
            z: 70.0,
            orientation: 0.0,
        }
    }

    #[test]
    fn the_room_event_lights_each_rune_as_its_room_clears_then_opens_emberseers_door() {
        // Arrange — two garrison mobs spawn in room 0, one in room 5.
        let mut brs = InstanceBlackrockSpire::default();
        let m0a = ObjectGuid::from_raw(700);
        let m0b = ObjectGuid::from_raw(701);
        let m5 = ObjectGuid::from_raw(705);
        brs.on_creature_create(NPC_BLACKHAND_SUMMONER, m0a, room_mob_at(0));
        brs.on_creature_create(NPC_BLACKHAND_SUMMONER, m0b, room_mob_at(0));
        brs.on_creature_create(NPC_BLACKHAND_SUMMONER, m5, room_mob_at(5));

        // A mob dying before the trigger is inert (the event has not started).
        brs.on_creature_death(NPC_BLACKHAND_SUMMONER, m0a);
        assert_eq!(brs.get_data(TYPE_ROOM_EVENT), ENCOUNTER_NOT_STARTED);

        // Act — entering UBRS sorts the rooms and starts the event.
        brs.on_area_trigger(
            AREATRIGGER_ENTER_UBRS,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(brs.get_data(TYPE_ROOM_EVENT), ENCOUNTER_IN_PROGRESS);
        let _ = brs.take_effects();

        // Killing both room-0 mobs lights room 0's rune (the five empty rooms also light on the first
        // death); room 5 still holds one mob, so the event is not done.
        brs.on_creature_death(NPC_BLACKHAND_SUMMONER, m0a);
        brs.on_creature_death(NPC_BLACKHAND_SUMMONER, m0b);
        let lit = brs.take_effects();
        let rune0 = *ROOM_RUNE_ENTRIES.first().expect("room 0 rune");
        assert!(lit.contains(&MapEffect::UseDoorOrButton(rune0)));
        assert_eq!(brs.get_data(TYPE_ROOM_EVENT), ENCOUNTER_IN_PROGRESS);

        // The last mob clears room 5 and completes the event, opening Emberseer's door.
        brs.on_creature_death(NPC_BLACKHAND_SUMMONER, m5);
        let done = brs.take_effects();
        let rune5 = *ROOM_RUNE_ENTRIES.get(5).expect("room 5 rune");
        assert!(done.contains(&MapEffect::UseDoorOrButton(rune5)));
        assert!(done.contains(&MapEffect::UseDoorOrButton(GO_EMBERSEER_IN)));
        assert_eq!(brs.get_data(TYPE_ROOM_EVENT), ENCOUNTER_DONE);
    }

    #[test]
    fn the_father_flame_brazier_runs_six_add_waves_then_summons_solakar() {
        // Arrange — the brazier arms the event (the GO-use signals via set_data IN_PROGRESS).
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_FLAMEWREATH, ENCOUNTER_IN_PROGRESS);

        // Act — drive the wave clock (1 ms kickoff, then four 30 s + two 40 s waves, then Solakar).
        let mut rookery_adds = 0;
        let mut solakar = false;
        for diff in [1, 30_000, 30_000, 30_000, 30_000, 40_000, 40_000] {
            brs.update(diff);
            for effect in brs.take_effects() {
                // Every summon despawns once dead or out of combat: the adds after five minutes,
                // Solakar after an hour. upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 300000` /
                // `HOUR * IN_MILLISECONDS`.
                if let MapEffect::SummonCreatureAtOocOrDead {
                    entry, despawn_ms, ..
                } = effect
                {
                    if entry == NPC_ROOKERY_HATCHER || entry == NPC_ROOKERY_GUARDIAN {
                        assert_eq!(despawn_ms, 300_000);
                        rookery_adds += 1;
                    } else if entry == NPC_SOLAKAR_FLAMEWREATH {
                        assert_eq!(despawn_ms, 3_600_000);
                        solakar = true;
                    }
                }
            }
        }

        // Assert — six waves of two adds, then Solakar, with the slot at SPECIAL.
        assert_eq!(rookery_adds, 12);
        assert!(solakar);
        assert_eq!(brs.get_data(TYPE_FLAMEWREATH), ENCOUNTER_SPECIAL);
    }

    #[test]
    fn the_altar_frees_the_incarcerators_and_grows_emberseer_to_full() {
        // Arrange — Emberseer and an Incarcerator spawn (the captor starts immune).
        let mut brs = InstanceBlackrockSpire::default();
        let emberseer = ObjectGuid::from_raw(800);
        let incarcerator = ObjectGuid::from_raw(801);
        brs.on_creature_create(NPC_PYROGUARD_EMBERSEER, emberseer, room_mob_at(0));
        brs.on_creature_create(NPC_BLACKHAND_INCARCERATOR, incarcerator, room_mob_at(0));
        let _ = brs.take_effects();

        // Act — the altar fires (the EventScript signals SPECIAL).
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_SPECIAL);
        let freed = brs.take_effects();

        // Assert — the captor's immunity drops and Emberseer emotes the ritual's start.
        assert!(freed.iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureUnitFlag { guid, on: false, .. } if *guid == incarcerator
        )));
        assert!(freed.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText { entry, .. } if *entry == NPC_PYROGUARD_EMBERSEER
        )));

        // His growth is the Emberseer Growing aura he casts on himself — its 3 s pulses (16049)
        // grow him and tell his AI, 20 of them over its 60 s — not an instance-side clock.
        // upstream: `DoProcessEmberseerEvent` — `pEmberseer->CastSpell(pEmberseer,
        // SPELL_EMBERSEER_GROWING, TRIGGERED_OLD_TRIGGERED)`.
        assert!(freed.contains(&MapEffect::CreatureCastSpellTriggered {
            caster: emberseer,
            target: emberseer,
            spell: SPELL_EMBERSEER_GROWING,
        }));
        brs.update(60_000);
        assert!(
            !brs.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::NotifyCreature { .. })),
            "the instance sends no growth pulses of its own"
        );
    }

    #[test]
    fn the_altar_event_suppresses_its_db_script_so_no_duplicate_emberseer_is_summoned() {
        // Arrange — the native handler for SEND_EVENT 4884.
        let altar = AltarOfEmberseer;

        // Act
        let suppresses = altar.suppresses_default();

        // Assert — the engine must skip dbscripts_on_event 4884 (a TEMP_SUMMON of a second
        // Pyroguard Emberseer). upstream: `ProcessEventId_event_spell_altar_emberseer`
        // returning `true`.
        assert!(
            suppresses,
            "AltarOfEmberseer must consume event 4884 or the DB row double-summons the boss"
        );
    }

    #[test]
    fn an_incarcerator_wipe_fails_the_emberseer_event_and_respawns_the_captors() {
        // Arrange — the altar started the event with one Incarcerator.
        let mut brs = InstanceBlackrockSpire::default();
        let emberseer = ObjectGuid::from_raw(809);
        let incarcerator = ObjectGuid::from_raw(810);
        brs.on_creature_create(NPC_PYROGUARD_EMBERSEER, emberseer, room_mob_at(0));
        brs.on_creature_create(NPC_BLACKHAND_INCARCERATOR, incarcerator, room_mob_at(0));
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_SPECIAL);
        let _ = brs.take_effects();

        // Act — an Incarcerator resets (a wipe).
        brs.on_creature_evade(NPC_BLACKHAND_INCARCERATOR, ObjectGuid::EMPTY);

        // Assert — the event fails, the captor is respawned, and a binding rune resets.
        assert_eq!(brs.get_data(TYPE_EMBERSEER), ENCOUNTER_FAIL);
        let effects = brs.take_effects();
        // Emberseer evades with them: his Reset clears the growth stacks and the evade strips the
        // growing aura, so the next altar use starts from zero. upstream: OnCreatureEvade
        // (NPC_BLACKHAND_INCARCERATOR) → `pEmberseer->AI()->EnterEvadeMode()`.
        assert!(effects.contains(&MapEffect::EvadeCreature(emberseer)));
        assert!(effects.contains(&MapEffect::RespawnCreature(incarcerator)));
        let rune0 = *EMBERSEER_RUNE_ENTRIES.first().expect("a rune");
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: rune0,
            open: false,
        }));
    }

    /// The port marks "the altar fired" as `TYPE_EMBERSEER` = SPECIAL, a state upstream never
    /// stores (its altar gate is the Emberseer Growing aura, which does not survive a restart). A
    /// lockout saved in that window must come back with the altar usable again, not soft-locked.
    /// upstream: `instance_blackrock_spire::Load` (it demotes only `IN_PROGRESS`)
    /// and `DoProcessEmberseerEvent`'s `HasAura(SPELL_EMBERSEER_GROWING)` gate.
    #[test]
    fn a_restart_after_the_altar_fired_leaves_the_altar_usable() {
        // Arrange — the altar fired, then the instance was saved.
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_SPECIAL);
        let saved = brs.persisted_state().expect("BRS persists its slots");

        // Act — a restart restores the save.
        let mut restored = InstanceBlackrockSpire::default();
        restored.restore_state(&saved);

        // Assert — the altar slot is clear again.
        assert_eq!(restored.get_data(TYPE_EMBERSEER), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn a_wipe_fails_the_flamewreath_waves() {
        // Arrange — the waves are running.
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_FLAMEWREATH, ENCOUNTER_IN_PROGRESS);
        brs.update(1);
        let _ = brs.take_effects();

        // Act — a Rookery add evades (a wipe).
        brs.on_creature_evade(NPC_ROOKERY_HATCHER, ObjectGuid::EMPTY);

        // Assert — the event fails (the wave clock stops; the brazier can re-arm it).
        assert_eq!(brs.get_data(TYPE_FLAMEWREATH), ENCOUNTER_FAIL);
    }

    #[test]
    fn the_stadium_trigger_summons_the_announcers_and_starts_the_first_wave() {
        // Arrange / Act — a player trips the arena trigger: Nefarius + Rend are summoned, event starts.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let summons: Vec<u32> = brs
            .take_effects()
            .iter()
            .filter_map(|e| match e {
                MapEffect::SummonCreatureAt { entry, .. } => Some(*entry),
                _ => None,
            })
            .collect();
        assert!(summons.contains(&NPC_LORD_VICTOR_NEFARIUS));
        assert!(summons.contains(&NPC_REND_BLACKHAND));
        assert_eq!(brs.get_data(TYPE_STADIUM), ENCOUNTER_IN_PROGRESS);

        // The announcers arrive: Nefarius (exposed for Gyth's buff) and Rend.
        let nefarius = ObjectGuid::from_raw(950);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        brs.on_creature_create(
            NPC_REND_BLACKHAND,
            ObjectGuid::from_raw(951),
            STADIUM_NEFARIUS_SPAWN,
        );
        assert_eq!(brs.select_guid(NPC_LORD_VICTOR_NEFARIUS), Some(nefarius));
        let _ = brs.take_effects();

        // His intro plays (INTRO_1 → INTRO_2 → HANDLER marker), then the first wave spawns. The
        // HANDLER marker arms the 1 s first-wave timer, which the same tick's leftover diff drains —
        // so collect every effect across the intro and confirm the chromatic whelp wave is summoned.
        let mut wave_summoned = false;
        for diff in [7_000, 5_000, 1_000] {
            brs.update(diff);
            wave_summoned |= brs.take_effects().iter().any(|e| {
                matches!(e, MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_CHROMATIC_WHELP)
            });
        }
        assert!(wave_summoned);
    }

    #[test]
    fn a_wipe_in_the_stadium_fails_it_and_despawns_the_announcers() {
        // Arrange — the event is under way with a summoned Nefarius.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let nefarius = ObjectGuid::from_raw(960);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        let _ = brs.take_effects();

        // Act — an arena mob evades (a wipe).
        brs.on_creature_evade(NPC_GYTH, ObjectGuid::EMPTY);

        // Assert — the event fails and the announcer is despawned.
        assert_eq!(
            brs.get_data(TYPE_STADIUM),
            world_core::scripts::ENCOUNTER_FAIL
        );
        assert!(
            brs.take_effects()
                .contains(&MapEffect::ForcedDespawnCreature(nefarius))
        );
    }

    #[test]
    fn emberseer_seals_his_door_on_the_pull_and_opens_it_on_death() {
        // Arrange / Act: Emberseer engages (combat door seals), then dies (it reopens + his exit opens).
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_IN_PROGRESS);
        assert!(brs.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: GO_DOORS,
            open: false,
        }));
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_DONE);
        let on_death = brs.take_effects();
        assert!(on_death.contains(&MapEffect::SetDoorOpen {
            entry: GO_DOORS,
            open: true,
        }));
        assert!(on_death.contains(&MapEffect::UseDoorOrButton(GO_EMBERSEER_OUT)));
    }

    #[test]
    fn the_arena_summons_a_passive_spectator_crowd_then_clears_it() {
        // Arrange: the arena event starts and its announcers arrive.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        brs.on_creature_create(
            NPC_LORD_VICTOR_NEFARIUS,
            ObjectGuid::from_raw(970),
            STADIUM_NEFARIUS_SPAWN,
        );
        brs.on_creature_create(
            NPC_REND_BLACKHAND,
            ObjectGuid::from_raw(971),
            STADIUM_NEFARIUS_SPAWN,
        );
        let _ = brs.take_effects();

        // Act: drive the intro to the HANDLER marker, collecting the spectator summons.
        let mut spectators = 0_usize;
        for diff in [7_000, 5_000, 1_000] {
            brs.update(diff);
            for effect in brs.take_effects() {
                if let MapEffect::SummonReactiveActor { react_state, .. } = effect {
                    assert_eq!(react_state, REACT_DEFENSIVE, "the crowd watches passively");
                    spectators += 1;
                }
            }
        }
        assert_eq!(spectators, 12, "the full balcony crowd is summoned");

        // The crowd reports its guids in and each files down to a seat (assigned in summon order).
        let guids: Vec<ObjectGuid> = (0..12u64).map(|i| ObjectGuid::from_raw(1000 + i)).collect();
        for (&entry, &guid) in STADIUM_SPECTATORS.iter().zip(guids.iter()) {
            brs.on_map_summon(entry, guid);
        }
        let filing = brs.take_effects();
        let moves = filing
            .iter()
            .filter(|e| matches!(e, MapEffect::CreatureMoveToPoint { .. }))
            .count();
        assert_eq!(moves, 12, "each spectator files down to a seat");
        let first_seat = STADIUM_SPECTATOR_SEATS.first().copied().expect("12 seats");
        let first_guid = guids.first().copied().expect("12 guids");
        assert!(filing.contains(&MapEffect::CreatureMoveToPoint {
            guid: first_guid,
            x: first_seat.0,
            y: first_seat.1,
            z: first_seat.2,
            point_id: POINT_SPECTATOR_SEAT,
        }));

        // The event's completion files them all out.
        brs.set_data(TYPE_STADIUM, ENCOUNTER_DONE);
        let cleared = brs.take_effects();
        for &guid in &guids {
            assert!(
                cleared.contains(&MapEffect::ForcedDespawnCreature(guid)),
                "spectator {guid:?} despawned at event end"
            );
        }
    }

    #[test]
    fn the_warchief_cue_walks_rend_off_and_despawns_him() {
        // Arrange: the arena event is live and its announcers have arrived.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let nefarius = ObjectGuid::from_raw(970);
        let rend = ObjectGuid::from_raw(971);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        brs.on_creature_create(NPC_REND_BLACKHAND, rend, STADIUM_REND_SPAWN);
        let _ = brs.take_effects();

        // Act: the WARCHIEF cue — the trash is cleared and Gyth is being readied.
        brs.handle_dialogue_step(DialogueStep {
            text: SAY_NEFARIUS_WARCHIEF,
            speaker: NPC_LORD_VICTOR_NEFARIUS,
            timer_ms: 0,
        });
        let effects = brs.take_effects();

        // Assert: Rend strides to his prep spot, despawns 5 s later, and Nefarius resumes his pacing.
        assert!(effects.contains(&MapEffect::CreatureMoveToPoint {
            guid: rend,
            x: STADIUM_REND_PREP.x,
            y: STADIUM_REND_PREP.y,
            z: STADIUM_REND_PREP.z,
            point_id: POINT_REND_PREP,
        }));
        assert!(effects.contains(&MapEffect::DespawnCreatureAfter {
            guid: rend,
            delay_ms: STADIUM_REND_DESPAWN_MS,
        }));
        assert!(effects.contains(&MapEffect::CreatureMoveWaypoint { guid: nefarius }));
    }

    /// Report 105: Rend must pivot to face the arena floor as the show opens, and the crowd must be
    /// facing it before it files down. The turn is an ORIENTATION-only effect, so it needs its own
    /// verb — a `CreatureMoveToPoint` cannot express "stand still, look that way".
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_spire/`
    /// `instance_blackrock_spire.cpp` `JustDidDialogueStep(NPC_BLACKHAND_HANDLER)` —
    /// `pRend->SetFacingTo(aStadiumLocs[5].o)` and the per-spectator
    /// `pSpectator->SetFacingTo(aSpectatorsTargetLocs[i].o)` ahead of its `MovePoint`
    #[test]
    fn the_show_turns_rend_and_the_crowd_to_face_the_arena() {
        // Arrange: the arena event is live and its announcers have arrived.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let nefarius = ObjectGuid::from_raw(960);
        let rend = ObjectGuid::from_raw(961);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        brs.on_creature_create(NPC_REND_BLACKHAND, rend, STADIUM_REND_SPAWN);
        let _ = brs.take_effects();

        // Act: the HANDLER cue — the intro is over and the show opens.
        brs.handle_dialogue_step(DialogueStep {
            text: NPC_BLACKHAND_HANDLER.cast_signed(),
            speaker: 0,
            timer_ms: 0,
        });
        let effects = brs.take_effects();

        // Assert: Rend turns to the announce spot's heading — Nefarius's orientation, not his own.
        assert!(
            effects.contains(&MapEffect::SetCreatureFacing {
                guid: rend,
                orientation: STADIUM_NEFARIUS_MOVE.orientation,
            }),
            "Rend pivots to face the arena floor"
        );

        // Act: the first spectator reports in at its staging spot.
        let spectator = ObjectGuid::from_raw(962);
        brs.on_map_summon(NPC_BLACKHAND_VETERAN, spectator);
        let effects = brs.take_effects();

        // Assert: it is turned to its SEAT's heading before it is sent down to sit in it.
        let &seat = STADIUM_SPECTATOR_SEATS.first().expect("twelve seats");
        let turn = effects
            .iter()
            .position(|e| {
                e == &MapEffect::SetCreatureFacing {
                    guid: spectator,
                    orientation: seat.3,
                }
            })
            .expect("the spectator is turned to its seat's heading");
        let walk = effects
            .iter()
            .position(
                |e| matches!(e, MapEffect::CreatureMoveToPoint { guid, .. } if *guid == spectator),
            )
            .expect("the spectator files down to its seat");
        assert!(turn < walk, "the turn comes before the walk, as upstream");
    }

    /// Report 104: the whole arena chain, end to end — seven trash waves, the concession dialogue,
    /// Rend striding off the balcony, and Gyth taking the field with Rend still to come off his back.
    /// A pin on the `stadium_waves` / `stadium_mobs_alive` / `stadium_timer` bookkeeping: any step
    /// that stops advancing strands the wing, because Rend is only killable once Gyth drops him.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_spire/`
    /// `instance_blackrock_spire.cpp` `DoSendNextStadiumWave` + `JustDidDialogueStep`
    #[test]
    fn the_arena_runs_every_wave_then_sends_rend_off_and_gyth_in() {
        // Arrange: the trigger summons the announcers; the intro dialogue runs to the HANDLER cue.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let nefarius = ObjectGuid::from_raw(970);
        let rend = ObjectGuid::from_raw(971);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        brs.on_creature_create(NPC_REND_BLACKHAND, rend, STADIUM_REND_SPAWN);
        let _ = brs.take_effects();
        brs.update(7_000); // SAY_NEFARIUS_INTRO_1's delay → INTRO_2
        brs.update(5_000); // INTRO_2's delay → the HANDLER marker, arming the first wave

        // Act: play the raid — kill everything each round, and let the clock run when nothing is up.
        let mut guid_counter = 1_000_u64;
        let mut waves_seen = 0_u32;
        let mut rend_walked_off = false;
        let mut gyth_summoned = false;
        for _ in 0..40 {
            let effects = brs.take_effects();
            let mut summoned = Vec::new();
            for effect in &effects {
                match effect {
                    MapEffect::SummonCreatureAt { entry, .. } => {
                        guid_counter += 1;
                        summoned.push((*entry, ObjectGuid::from_raw(guid_counter)));
                        if *entry == NPC_GYTH {
                            gyth_summoned = true;
                        }
                    }
                    MapEffect::CreatureMoveToPoint { guid, point_id, .. }
                        if *guid == rend && *point_id == POINT_REND_PREP =>
                    {
                        rend_walked_off = true;
                    }
                    _ => {}
                }
            }
            if summoned.iter().any(|&(entry, _)| {
                matches!(
                    entry,
                    NPC_CHROMATIC_WHELP | NPC_CHROMATIC_DRAGON | NPC_BLACKHAND_HANDLER
                )
            }) {
                waves_seen += 1;
            }
            if summoned.is_empty() {
                brs.update(60_000);
                continue;
            }
            for &(entry, guid) in &summoned {
                brs.on_creature_create(entry, guid, STADIUM_WAVE_SPAWN);
            }
            for &(entry, guid) in &summoned {
                brs.on_creature_death(entry, guid);
            }
        }

        // Assert: all seven waves went out, Rend left the balcony, and Gyth rode in.
        assert_eq!(
            waves_seen,
            u32::from(MAX_STADIUM_WAVES),
            "every trash wave is sent"
        );
        assert!(
            rend_walked_off,
            "the WARCHIEF cue walks Rend off the balcony"
        );
        assert!(gyth_summoned, "Gyth takes the field once Rend is clear");
    }

    #[test]
    fn stadium_wave_mobs_and_gyth_are_walked_to_the_arena_center() {
        // Arrange — the arena event is live.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        brs.on_creature_create(
            NPC_LORD_VICTOR_NEFARIUS,
            ObjectGuid::from_raw(980),
            STADIUM_NEFARIUS_SPAWN,
        );
        let _ = brs.take_effects();

        // Act — a summoned wave whelp lands at the east wall.
        let whelp = ObjectGuid::from_raw(981);
        brs.on_creature_create(NPC_CHROMATIC_WHELP, whelp, STADIUM_WAVE_SPAWN);
        let effects = brs.take_effects();

        // Assert — it charges to (a ±5 yd scatter around, x clamped) the stadium center, so the
        // wave engages a raid holding the floor instead of idling out of aggro range.
        let (x, y, z) = effects
            .iter()
            .find_map(|e| match e {
                MapEffect::CreatureMoveToPoint {
                    guid,
                    x,
                    y,
                    z,
                    point_id: POINT_STADIUM,
                } if *guid == whelp => Some((*x, *y, *z)),
                _ => None,
            })
            .expect("the wave mob is walked in");
        assert!(
            x <= STADIUM_CENTER.x && STADIUM_CENTER.x - x <= STADIUM_CENTER_SCATTER,
            "x {x} within the clamped scatter of {}",
            STADIUM_CENTER.x
        );
        assert!(
            (y - STADIUM_CENTER.y).abs() <= STADIUM_CENTER_SCATTER,
            "y {y} within the scatter of {}",
            STADIUM_CENTER.y
        );
        assert!((z - STADIUM_CENTER.z).abs() < f32::EPSILON);

        // Gyth rides straight to the center.
        let gyth = ObjectGuid::from_raw(982);
        brs.on_creature_create(NPC_GYTH, gyth, STADIUM_GYTH_SPAWN);
        assert!(
            brs.take_effects()
                .contains(&MapEffect::CreatureMoveToPoint {
                    guid: gyth,
                    x: STADIUM_CENTER.x,
                    y: STADIUM_CENTER.y,
                    z: STADIUM_CENTER.z,
                    point_id: POINT_STADIUM,
                })
        );
    }

    #[test]
    fn a_stadium_wipe_despawns_the_evading_wave_mobs_and_gyth() {
        // Arrange — the event is running and Gyth has been summoned (and tracked).
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        brs.on_creature_create(
            NPC_LORD_VICTOR_NEFARIUS,
            ObjectGuid::from_raw(985),
            STADIUM_NEFARIUS_SPAWN,
        );
        let gyth = ObjectGuid::from_raw(986);
        brs.on_creature_create(NPC_GYTH, gyth, STADIUM_GYTH_SPAWN);
        let _ = brs.take_effects();

        // Act — a wave mob evades (a wipe).
        let whelp = ObjectGuid::from_raw(987);
        brs.on_creature_evade(NPC_CHROMATIC_WHELP, whelp);

        // Assert — the event fails and both the evader and the live Gyth are cleaned off the floor.
        assert_eq!(brs.get_data(TYPE_STADIUM), ENCOUNTER_FAIL);
        let effects = brs.take_effects();
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(whelp)));
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(gyth)));

        // A straggler evading after the first flipped the event to FAIL still despawns itself.
        let dragon = ObjectGuid::from_raw(988);
        brs.on_creature_evade(super::NPC_CHROMATIC_DRAGON, dragon);
        assert!(
            brs.take_effects()
                .contains(&MapEffect::ForcedDespawnCreature(dragon))
        );
    }

    #[test]
    fn the_victory_outro_walks_nefarius_off_the_balcony_once() {
        // Arrange — the event is live and Gyth is the last arena mob standing.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let nefarius = ObjectGuid::from_raw(990);
        brs.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, nefarius, STADIUM_NEFARIUS_SPAWN);
        brs.stadium_mobs_alive = 1;
        let _ = brs.take_effects();

        // Act — Gyth falls: Nefarius concedes and the event completes.
        brs.on_creature_death(NPC_GYTH, ObjectGuid::from_raw(991));
        assert_eq!(brs.get_data(TYPE_STADIUM), ENCOUNTER_DONE);
        let _ = brs.take_effects();

        // Assert — five seconds later the trailing REND marker fires: Nefarius walks to Rend's
        // exit and despawns 5 s on.
        brs.update(5_000);
        let outro = brs.take_effects();
        assert!(outro.contains(&MapEffect::CreatureMoveToPoint {
            guid: nefarius,
            x: STADIUM_REND_PREP.x,
            y: STADIUM_REND_PREP.y,
            z: STADIUM_REND_PREP.z,
            point_id: POINT_STADIUM,
        }));
        assert!(outro.contains(&MapEffect::DespawnCreatureAfter {
            guid: nefarius,
            delay_ms: STADIUM_REND_DESPAWN_MS,
        }));

        // The marker ends the dialogue — the outro fires exactly once.
        brs.update(60_000);
        assert!(brs.take_effects().is_empty());
    }

    #[test]
    fn only_the_announcer_rend_is_held_player_immune() {
        // Arrange — the trigger's announcer Rend arrives before any wave has been sent.
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_area_trigger(
            AREATRIGGER_STADIUM,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let announcer = ObjectGuid::from_raw(995);
        brs.on_creature_create(NPC_REND_BLACKHAND, announcer, STADIUM_REND_SPAWN);
        assert!(brs.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureUnitFlag { guid, on: true, .. } if *guid == announcer
        )));

        // Act — the combat Rend Gyth drops at 11 % (every wave already sent).
        brs.stadium_waves = MAX_STADIUM_WAVES + 1;
        let combat_rend = ObjectGuid::from_raw(996);
        brs.on_creature_create(NPC_REND_BLACKHAND, combat_rend, STADIUM_REND_SPAWN);

        // Assert — the boss stays attackable (no immune flag is queued for him).
        assert!(
            !brs.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::SetCreatureUnitFlag { .. })),
            "the combat Rend must not inherit the announcer's player-immunity"
        );
    }

    #[test]
    fn drakkisaths_death_opens_the_twin_doors() {
        let mut brs = InstanceBlackrockSpire::default();
        brs.on_creature_death(NPC_DRAKKISATH, shared::ObjectGuid::EMPTY);
        let effects = brs.take_effects();
        assert_eq!(brs.get_data(TYPE_DRAKKISATH), ENCOUNTER_DONE);
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_DRAKKISATH_DOOR_1)));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_DRAKKISATH_DOOR_2)));
    }

    /// The three fleeing-elite summons, in path order, made through The Beast. upstream: the
    /// `aBeastLocs` loop's `pBeast->SummonCreature(NPC_BLACKHAND_ELITE, …)` + `MoveWaypoint(i)`.
    fn beast_intro_summons(beast: ObjectGuid) -> Vec<MapEffect> {
        (0_u32..)
            .zip(BEAST_INTRO_LOCS)
            .map(|(path_id, position)| MapEffect::SummonCreatureOnPath {
                entry: NPC_BLACKHAND_ELITE,
                position,
                despawn_ms: 0,
                path_id,
                run: false,
                remove_npc_flags: 0,
                summoner: beast,
            })
            .collect()
    }

    #[test]
    fn entering_the_furnace_flees_three_elites_down_their_paths_once() {
        // Arrange — The Beast stands in his lair.
        let mut brs = InstanceBlackrockSpire::default();
        let beast = ObjectGuid::from_raw(1_100);
        brs.on_creature_create(NPC_THE_BEAST, beast, room_mob_at(0));

        // Act — a player crosses the Furnace entry trigger.
        brs.on_area_trigger(
            AREATRIGGER_BEAST_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — three Blackhand Elites spawn at the lair mouth on paths 0/1/2, once.
        let intro = brs.take_effects();
        for summon in beast_intro_summons(beast) {
            assert!(intro.contains(&summon), "missing intro summon: {summon:?}");
        }
        brs.on_area_trigger(
            AREATRIGGER_BEAST_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(brs.take_effects().is_empty(), "the intro plays only once");
    }

    #[test]
    fn crossing_to_the_dark_chamber_sends_the_beast_on_patrol_once_and_replays_a_missed_intro() {
        // Arrange — The Beast stands in his lair; nobody crossed the entry trigger.
        let mut brs = InstanceBlackrockSpire::default();
        let beast = ObjectGuid::from_raw(1_101);
        brs.on_creature_create(NPC_THE_BEAST, beast, room_mob_at(0));

        // Act — a player crosses the dark-chamber trigger directly.
        brs.on_area_trigger(
            AREATRIGGER_BEAST_AGGRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — the Beast is cued onto his patrol AND the skipped intro plays.
        let effects = brs.take_effects();
        assert!(effects.contains(&MapEffect::NotifyCreature {
            target: beast,
            sender: beast,
            event: EVENT_BEAST_LEAVE_LAIR,
        }));
        for summon in beast_intro_summons(beast) {
            assert!(
                effects.contains(&summon),
                "missing intro summon: {summon:?}"
            );
        }

        // Both are once-only: re-crossing either trigger is inert.
        brs.on_area_trigger(
            AREATRIGGER_BEAST_AGGRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        brs.on_area_trigger(
            AREATRIGGER_BEAST_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(brs.take_effects().is_empty());
    }

    #[test]
    fn the_beasts_corpse_decaying_pops_finkle_einhorn_out_at_the_spot() {
        // Arrange — The Beast lies dead where he fell.
        let mut brs = InstanceBlackrockSpire::default();
        let beast = ObjectGuid::from_raw(1_102);
        let fell_at = room_mob_at(0);

        // Act — his corpse leaves the map (looted/skinned decay).
        brs.on_creature_corpse_removed(NPC_THE_BEAST, beast, fell_at);

        // Assert — Finkle Einhorn is summoned right there (upstream: the corpse's 16710 self-cast).
        assert!(brs.take_effects().contains(&MapEffect::SummonCreatureAt {
            entry: NPC_FINKLE_EINHORN,
            position: fell_at,
            despawn_ms: 0,
        }));
    }

    #[test]
    fn another_corpse_decaying_summons_nobody() {
        // Arrange
        let mut brs = InstanceBlackrockSpire::default();

        // Act — a garrison mob's corpse decays.
        brs.on_creature_corpse_removed(
            NPC_BLACKHAND_SUMMONER,
            ObjectGuid::from_raw(1_103),
            room_mob_at(1),
        );

        // Assert
        assert!(brs.take_effects().is_empty());
    }

    #[test]
    fn the_lair_triggers_are_inert_without_the_beast() {
        // Arrange — no Beast was created (upstream hangs both arms off the stored pBeast).
        let mut brs = InstanceBlackrockSpire::default();

        // Act — both triggers fire.
        brs.on_area_trigger(
            AREATRIGGER_BEAST_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        brs.on_area_trigger(
            AREATRIGGER_BEAST_AGGRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — nothing happens, and neither once-flag burns (a later crossing still works).
        assert!(brs.take_effects().is_empty());
        assert!(!brs.beast_intro_done);
        assert!(!brs.beast_out_of_lair);
    }

    /// Map 229 is a saved instance (`instance_template.reset_delay = 3`), so a restart must not cost
    /// the raid its downed bosses: every finished slot round-trips through `instance.data`, while an
    /// encounter that was running when the server stopped restarts (the `IN_PROGRESS` → `NOT_STARTED`
    /// clamp lives in `decode_instance_data`, which every `restore_state` is fed from).
    /// upstream: `instance_blackrock_spire::SetData`'s six-slot `saveStream` + `Load`'s demotion loop.
    #[test]
    fn a_restart_restores_the_downed_bosses_and_restarts_the_interrupted_one() {
        // Arrange — the room event and Emberseer are done, the Stadium is mid-fight.
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_ROOM_EVENT, ENCOUNTER_DONE);
        brs.set_data(TYPE_EMBERSEER, ENCOUNTER_DONE);
        brs.set_data(TYPE_STADIUM, ENCOUNTER_IN_PROGRESS);
        brs.set_data(TYPE_DRAKKISATH, ENCOUNTER_DONE);
        let saved = world_core::scripts::encode_instance_data(
            &brs.persisted_state()
                .expect("blackrock spire is a saved instance and persists its slots"),
        );

        // Act — the instance is recreated from `instance.data` after the restart.
        let mut restored = InstanceBlackrockSpire::default();
        restored.restore_state(&world_core::scripts::decode_instance_data(&saved));

        // Assert — the finished encounters stay finished; the interrupted one restarts.
        assert_eq!(restored.get_data(TYPE_ROOM_EVENT), ENCOUNTER_DONE);
        assert_eq!(restored.get_data(TYPE_EMBERSEER), ENCOUNTER_DONE);
        assert_eq!(restored.get_data(TYPE_DRAKKISATH), ENCOUNTER_DONE);
        assert_eq!(restored.get_data(TYPE_STADIUM), ENCOUNTER_NOT_STARTED);
        assert_eq!(restored.get_data(TYPE_FLAMEWREATH), ENCOUNTER_NOT_STARTED);
    }

    /// …and the doors a completed slot leaves open re-derive that state as their gameobjects spawn,
    /// so a returning raid does not find Emberseer's cleared hall sealed again.
    /// upstream: `instance_blackrock_spire::OnObjectCreate`'s `GetData(...) == DONE` arms.
    #[test]
    fn a_restored_lockouts_doors_reopen_as_they_spawn() {
        // Arrange — a lockout with the room event and Emberseer done, the Stadium untouched.
        let mut brs = InstanceBlackrockSpire::default();
        brs.restore_state(&[
            ENCOUNTER_DONE,
            ENCOUNTER_DONE,
            ENCOUNTER_NOT_STARTED,
            ENCOUNTER_NOT_STARTED,
            ENCOUNTER_NOT_STARTED,
            ENCOUNTER_NOT_STARTED,
        ]);

        // Act — the three tracked doors spawn with the grid.
        brs.on_object_create(GO_EMBERSEER_IN, ObjectGuid::from_raw(2_001));
        brs.on_object_create(GO_EMBERSEER_OUT, ObjectGuid::from_raw(2_002));
        brs.on_object_create(GO_GYTH_EXIT_DOOR, ObjectGuid::from_raw(2_003));

        // Assert — the two cleared wings stand open; the unfought arena's exit stays shut.
        let effects = brs.take_effects();
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_EMBERSEER_IN,
            open: true,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_EMBERSEER_OUT,
            open: true,
        }));
        assert!(!effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_GYTH_EXIT_DOOR,
            open: true,
        }));
    }
}

#[cfg(test)]
mod text_tests {
    use shared::ObjectGuid;
    use world_core::scripts::{ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        EMOTE_EMBERSEER_FULL, EMOTE_EMBERSEER_NEAR, EMOTE_GYTH_KNOCKED_OFF, EVENT_EMBERSEER_GROW,
        EmberseerAi, GythAi, InstanceBlackrockSpire, NPC_GYTH, NPC_LORD_VICTOR_NEFARIUS,
        NPC_PYROGUARD_EMBERSEER, NPC_REND_BLACKHAND, NPC_ROOKERY_HATCHER, SAY_EMBERSEER_FREE,
        SAY_NEFARIUS_BUFF_GYTH, SAY_ROOKERY_EVENT_START, TYPE_FLAMEWREATH,
    };

    /// `SMSG_MESSAGECHAT`.
    const SMSG_MESSAGECHAT: u16 = 0x0096;

    fn chats(map: &mut ScriptHarness, who: ObjectGuid) -> usize {
        map.sent_opcodes(who)
            .into_iter()
            .filter(|&op| op == SMSG_MESSAGECHAT)
            .count()
    }

    fn grow(map: &mut ScriptHarness, emberseer: ObjectGuid) {
        map.dispatch(emberseer, |script, ctx| {
            script.on_notify(ctx, emberseer, EVENT_EMBERSEER_GROW);
        });
    }

    /// A map script that only hands Gyth his Nefarius.
    struct NefariusOnly(ObjectGuid);

    impl MapScript for NefariusOnly {
        fn set_data(&mut self, _kind: u32, _value: u32) {}
        fn get_data(&self, _kind: u32) -> u32 {
            0
        }
        fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
            (kind == NPC_LORD_VICTOR_NEFARIUS).then_some(self.0)
        }
    }

    /// Emberseer announces his growth: an emote at the halfway stack, and at full strength the
    /// full-strength emote and his "free" line.
    /// upstream: `boss_pyroguard_emberseer.cpp` `DoHandleEmberseerGrowing` — `EMOTE_NEAR` at
    /// `MAX_GROWING_STACKS / 2`, `EMOTE_FULL` + `SAY_FREE` at `MAX_GROWING_STACKS`.
    #[tokio::test]
    async fn emberseer_announces_half_and_full_strength() {
        // Arrange
        let mut map = ScriptHarness::new().with_script_texts([
            (EMOTE_EMBERSEER_NEAR, "near"),
            (EMOTE_EMBERSEER_FULL, "full"),
            (SAY_EMBERSEER_FREE, "free"),
        ]);
        let player = map.spawn_player();
        let emberseer = map.spawn_scripted(
            NPC_PYROGUARD_EMBERSEER,
            Box::<EmberseerAi>::default(),
            |_| {},
        );
        let _ = map.sent_opcodes(player);

        // Act / Assert — nine stacks are silent, the tenth emotes.
        for _ in 0..9 {
            grow(&mut map, emberseer);
        }
        assert_eq!(chats(&mut map, player), 0);
        grow(&mut map, emberseer);
        assert_eq!(chats(&mut map, player), 1);
        // Stacks 11..=19 are silent, the twentieth emotes and speaks.
        for _ in 0..9 {
            grow(&mut map, emberseer);
        }
        assert_eq!(chats(&mut map, player), 0);
        grow(&mut map, emberseer);
        assert_eq!(chats(&mut map, player), 2);
    }

    /// Nefarius taunts as he buffs Gyth at half health, and Rend's summon is announced as knocked
    /// off the drake. upstream: `boss_gyth.cpp` — `DoScriptText(SAY_NEFARIUS_BUFF_GYTH, pNefarius)`
    /// in `UpdateAI`, `DoScriptText(EMOTE_KNOCKED_OFF, pSummoned)` in `JustSummoned`.
    #[tokio::test]
    async fn gyth_hears_nefarius_at_half_health_and_announces_rend_knocked_off() {
        // Arrange
        let mut map = ScriptHarness::new().with_script_texts([
            (SAY_NEFARIUS_BUFF_GYTH, "taste"),
            (EMOTE_GYTH_KNOCKED_OFF, "knocked off"),
        ]);
        let player = map.spawn_player();
        let nefarius = map.spawn_creature(NPC_LORD_VICTOR_NEFARIUS, |_| {});
        let mut map = map.with_map_script(Box::new(NefariusOnly(nefarius)));
        let gyth = map.spawn_scripted(NPC_GYTH, Box::<GythAi>::default(), |c| {
            c.health = c.max_health * 2 / 5;
        });
        map.engage(gyth, player);
        let _ = map.sent_opcodes(player);

        // Act — a tick below half health.
        map.update(gyth, 1);

        // Assert — Nefarius speaks.
        assert_eq!(chats(&mut map, player), 1);

        // Act — Rend lands from the Summon Rend cast.
        let rend = map.spawn_creature(NPC_REND_BLACKHAND, |_| {});
        map.dispatch(gyth, |script, ctx| {
            script.on_summoned(ctx, rend, NPC_REND_BLACKHAND);
        });

        // Assert — the knocked-off emote.
        assert_eq!(chats(&mut map, player), 1);
    }

    /// The first Rookery wave opens with a Hatcher's line. upstream:
    /// `instance_blackrock_spire.cpp` `DoSendNextFlamewreathWave` —
    /// `if (pSummoned && m_uiFlamewreathWaveCount == 0) DoScriptText(SAY_ROOKERY_EVENT_START, …)`.
    #[test]
    fn the_first_rookery_wave_announces_the_event() {
        // Arrange — the brazier arms the waves; the first wave is sent.
        let mut brs = InstanceBlackrockSpire::default();
        brs.set_data(TYPE_FLAMEWREATH, ENCOUNTER_IN_PROGRESS);
        brs.update(1);
        let _ = brs.take_effects();
        let says_start = |effects: &[MapEffect]| {
            effects
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        MapEffect::MonsterScriptTextGuid {
                            text_id: SAY_ROOKERY_EVENT_START,
                            ..
                        }
                    )
                })
                .count()
        };

        // Act — the two Hatchers land.
        let at = super::ROOKERY_EVENT_SPAWN;
        brs.on_creature_create(NPC_ROOKERY_HATCHER, ObjectGuid::from_raw(1_001), at);
        brs.on_creature_create(NPC_ROOKERY_HATCHER, ObjectGuid::from_raw(1_002), at);

        // Assert — exactly one line, spoken by a Hatcher of the wave.
        assert_eq!(says_start(&brs.take_effects()), 1);

        // A later wave's Hatcher says nothing.
        brs.update(30_000);
        let _ = brs.take_effects();
        brs.on_creature_create(NPC_ROOKERY_HATCHER, ObjectGuid::from_raw(1_003), at);
        assert_eq!(says_start(&brs.take_effects()), 0);
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// Pyroguard Emberseer's caged Fire Shield goes out only while he lacks it.
    /// upstream: `boss_pyroguard_emberseer.cpp` `Reset` (`DoCastSpellIfCan(m_creature,
    /// SPELL_FIRE_SHIELD, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`)
    #[tokio::test]
    async fn emberseers_fire_shield_is_cast_only_while_absent() {
        let mut shield = SpellTemplate::test_zeroed();
        shield.id = SPELL_EMBERSEER_FIRE_SHIELD;
        shield.effect = [6, 0, 0];
        shield.apply_aura = [4, 0, 0];
        shield.implicit_target_a = [1, 0, 0];
        shield.spell_visual = 1;
        let mut map = ScriptHarness::new()
            .with_map_id(229, 1)
            .with_spells([shield]);
        let player = map.spawn_player();
        let emberseer = map.spawn_creature(NPC_PYROGUARD_EMBERSEER, |_| {});
        map.apply_aura(emberseer, emberseer, SPELL_EMBERSEER_FIRE_SHIELD);
        let _ = map.sent_opcodes(player);

        EmberseerAi::default().reset(&mut map.ctx(emberseer));

        assert!(
            map.spell_go_targets(player, SPELL_EMBERSEER_FIRE_SHIELD)
                .is_empty()
        );
    }

    /// Gyth mounts Rend with an untriggered cast, announced with `SMSG_SPELL_START`.
    /// upstream: `boss_gyth.cpp` `Reset` (`DoCastSpellIfCan(m_creature, SPELL_REND_MOUNTS)`)
    #[tokio::test]
    async fn gyth_mounts_rend_with_an_untriggered_cast() {
        /// `SMSG_SPELL_START`.
        const SMSG_SPELL_START: u16 = 0x0131;
        let mut mount = SpellTemplate::test_zeroed();
        mount.id = SPELL_REND_MOUNTS;
        mount.effect = [6, 0, 0];
        mount.apply_aura = [4, 0, 0];
        mount.implicit_target_a = [1, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(229, 1)
            .with_spells([mount]);
        let player = map.spawn_player();
        let gyth = map.spawn_creature(NPC_GYTH, |_| {});
        let _ = map.sent_opcodes(player);

        GythAi::default().reset(&mut map.ctx(gyth));

        assert!(map.sent_opcodes(player).contains(&SMSG_SPELL_START));
    }
}
