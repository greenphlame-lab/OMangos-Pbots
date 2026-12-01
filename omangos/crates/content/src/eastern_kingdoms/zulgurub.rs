//! Zul'Gurub boss scripts (the C++ `zulgurub/` tree).
//!
//! These bosses run their ability rotations through the data-driven creature spell-list engine
//! (ADR 0009 — `creature_template.spelllist`), swapping lists between phases with
//! [`ScriptCtx::set_spell_list`](world_core::world::ScriptCtx::set_spell_list). A boss
//! `CreatureScript` here owns only the phase transitions and their one-shot side effects. Ported:
//!
//! - **High Priest Venoxis** (`boss_venoxis`): the troll-priest phase (list 1), the serpent
//!   transform at 50% health (Snake Form morph + an instant Poison Cloud + the Virulent Poison
//!   self-proc + a threat reset, swapping to list 2), the list-3 swap at 25%, and the Frenzy at 20%.
//! - **High Priestess Mar'li** (`boss_marli`): the egg-hatch on aggro, the 60-second two-way
//!   spider-form transform (swapping between her troll and spider lists, with a threat reset into
//!   spider form), and the Charge at a random player re-armed each time her Enveloping Webs lands.
//! - **Renataki** (`boss_renataki`): the spawn visuals, the Vanish (he stealths via the list, his AI
//!   suspends, and he reappears next to a random player when the stealth aura's own duration runs
//!   out — that duration is the upstream `RENATAKI_VANISH_DELAY` the C++ registers but never arms by
//!   hand), and the Thousand Blades fan-out (a triggered copy to up to nine other players).
//! - **High Priestess Jeklik** (`boss_jeklik`): on aggro she morphs into her bat form and flies up
//!   from her ledge (an airborne spline; on arrival she resumes the chase), the bat-form /
//!   troll-form phase swap at 50% health (with a threat reset), the Frenzied Bats (rooted, hovering,
//!   attacking a random raider) and Bat Riders (hovering, untargetable, raining Liquid Fire — the
//!   first of the pair waits 15s before dropping its fire) her lists / script summon, and the
//!   shriek/heal lines. Her summons levitate and hover; she levitates in bat form and fires up to
//!   the ledge with [`ScriptCtx::fly_to_point`]. The Bat
//!   Riders bank into their bombing *flight path* (the upstream `MovePath(1)`) via
//!   [`ScriptCtx::summon_on_path`]: entry 14750 has no `creature_movement_template` rows upstream, so
//!   the circular sweep over the chamber is authored in migration `0072`. Their own AI
//!   ([`BatRiderAi`] — Thrash, a Demoralizing Shout + becoming targetable when pulled normally, and a
//!   sub-40%-health Unstable Concoction self-detonate; a Jeklik-summoned rider stays passive) is
//!   ported.
//!
//! - **Hakkar** (`boss_hakkar`): the Double Attack self-buff and the Hakkar Power stacks on spawn
//!   (one stack per still-living High Priest, scaling his health and damage — the just-built aura
//!   stacking subsystem), his aggro line, and the sub-5%-health Enrage (his spell list parks Enrage
//!   behind a 100-minute timer; upstream wipes that cooldown at 5% so it fires — we cast it once).
//!   His Blood Siphon (each struck target drains health back into him) and Hakkar Power Down (the
//!   stack-removal hit the instance fires on each High Priest's death) run as [`SpellScript`]s.
//!   **Sequenced**: the Aspect-of-each-priest list casts are gated by `combat_condition` (an ADR 0009
//!   selector not yet built — they fail closed for now).
//!
//! - **High Priest Thekal** + **Zealot Lor'Khan** + **Zealot Zath** (`boss_thekal`,
//!   `mob_zealot_lorkhan`, `mob_zealot_zath`): the feign-death / resurrect trio. Each carries death
//!   prevention; a killing blow clamps it to 1 HP and triggers a feign (untargetable, dead
//!   stand-state, Pacify Self, combat suspended, its instance slot → SPECIAL, a 10-second resurrect
//!   timer). A feigned member resurrects to full and rejoins UNLESS all three are feigned at once —
//!   then the adds stay down and Thekal, after a 5-second resurrection-visual beat, assumes Tiger
//!   form (phase-2 list, death prevention dropped) and enrages below 11%. The new
//!   [`CreatureScript::just_prevented_death`](world_core::scripts::CreatureScript::just_prevented_death)
//!   hook drives the feign; the upstream `ThekalResurrect` `SpellScript` is inlined into each AI's
//!   resurrect timer (a `SpellScript` cannot reach the caster's AI across our split architecture).
//!
//! - **Bloodlord Mandokir** + **Ohgan** (`boss_mandokir`, `mob_ohgan`): his event begins when a
//!   Vilebranch Speaker dies (a DB `EventAI` row sets `TYPE_OHGAN == SPECIAL`), sending Mandokir off
//!   his perch to the floor where he drops his immunity and pulls the raid. On aggro he rings the
//!   arena with 19 Chained Spirits (which resurrect anyone he or Ohgan slays), unmounts, and summons
//!   his raptor Ohgan (whose death enrages him). His Threatening Gaze pings him as it lands on a
//!   player (he watches + remembers their threat) and as it releases (if they out-threatened the
//!   mark he yanks them into sight and charges); every third kill levels him up (with Jin'do's
//!   cheer). His rotation is the data-driven spell list; Ohgan sunders on a timer.
//!
//! - **High Priestess Arlokk** + the **Zulian Prowlers** (`boss_arlokk`, `npc_zulian_prowler`):
//!   ringing the Gong of Bethekk summons her (the gong goober's event dbscript) and seals her
//!   chamber's forcefield. She plants a periodic prowler-summon aura on one panther trigger per side
//!   (picked from the instance's left/right stores), toggles troll ⟷ panther form every 30/120s
//!   (wiping threat into panther form), taunts her marked feast target, and periodically vanishes —
//!   deep-invisible and combat-suspended for 50s, picking a fresh victim after 10s. Her rotation is
//!   the data-driven spell list; on a wipe she despawns (she is a summon) and re-arms the gong, on
//!   death she opens the forcefield and sheds a Hakkar Power stack. The prowlers sneak and run to her
//!   wall shield.
//!
//! The **`zulgurubScripts.cpp`** spell/aura scripts: Hazza'rah's [`SummonNightmareIllusion`]
//! (24728 fans out 24681 + 24729 — three Nightmare Illusions per Sleep phase), Jin'do's
//! [`DelusionsOfJindo`] (24306 → 24308, every curse summons a Shade) with the Shade's opener
//! casts as [`ShadeOfJindoAi`] (the `SummonShadeOfJindo` `OnSummon`), and the trash
//! [`WyvernSting`] (24335 — the expiring sleep hands over the 24336 damage `DoT`).
//!
//! The **`instance_zulgurub`** [`MapScript`] (map 309) tracks the eight encounter slots and drives:
//! each High Priest's death (slot → `DONE`) makes the stored Hakkar shed one Power stack
//! ([`MapEffect::CreatureCastSpell`]); Arlokk's forcefield opens/closes with her encounter state and
//! her wipe re-arms the gong; the panther triggers are split left/right for her prowler summons;
//! Mandokir's `OHGAN` `SPECIAL` walks him downstairs; and Hakkar booms his one-shot warnings as
//! players cross the entrance / altar area triggers ([`MapScript::on_area_trigger`]); and a Mar'li
//! or Arlokk wipe re-arms her spider eggs / the gong (each boss's `on_evade` reports `FAIL`).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/zulgurub/` [`boss_venoxis`],
//! [`boss_marli`], [`boss_renataki`], [`boss_jeklik`], [`boss_hakkar`], [`boss_thekal`],
//! [`boss_mandokir`], [`boss_arlokk`], [`instance_zulgurub`].

use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};
use world_core::ai::cast_flag;
use world_core::scripts::{
    AreaTriggerPlayer, AuraRemoveMode, AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL,
    ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, GoUseScript, MapEffect,
    MapScript, SpellScript,
};
use world_core::world::{EventCtx, ScriptCtx, TempSpawn};

use shared::ObjectGuid;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// `TYPE_VENOXIS` — his encounter slot on the Zul'Gurub instance. `map_set_data(TYPE_VENOXIS, ...)`
/// routes to [`InstanceZulgurub::set_data`], which sheds a Hakkar Power stack on his death.
/// upstream: zulgurub.h.
const TYPE_VENOXIS: u32 = 1;

// upstream: the `boss_venoxis` `enum` (script_texts ids + spells + spell-list ids).
const SAY_TRANSFORM: i32 = -1_309_000;
const SAY_DEATH: i32 = -1_309_001;

/// The serpent transform (a morph aura) at 50% health.
const SPELL_SNAKE_FORM: u32 = 23_849;
/// An instant cloud dropped the moment he changes form.
const SPELL_POISON_CLOUD: u32 = 23_861;
/// The serpent's passive damage proc, self-applied on transform.
const SPELL_VIRULENT_POISON_PROC: u32 = 22_413;
/// The 20% frenzy.
const SPELL_FRENZY: u32 = 23_537;

/// The troll-priest rotation. upstream: `SPELL_LIST_PHASE_1`.
const SPELL_LIST_PHASE_1: u32 = 1_450_701;
/// The serpent rotation. upstream: `SPELL_LIST_PHASE_2`.
const SPELL_LIST_PHASE_2: u32 = 1_450_702;
/// The enraged serpent rotation. upstream: `SPELL_LIST_PHASE_3`.
const SPELL_LIST_PHASE_3: u32 = 1_450_703;

/// The serpent transform threshold (50% health). upstream: `GetHealthPercent() > 50.f` (break).
const PHASE_2_HEALTH_PCT: f32 = 0.50;
/// The list-3 swap threshold (25% health). upstream: `GetHealthPercent() < 25.f`.
const PHASE_3_HEALTH_PCT: f32 = 0.25;
/// The frenzy threshold (20% health). upstream: `GetHealthPercent() < 20.f`.
const FRENZY_HEALTH_PCT: f32 = 0.20;

/// upstream: `boss_venoxisAI` (a `CombatAI` with three timerless phase actions).
#[derive(Default)]
pub struct VenoxisAi {
    /// Whether the serpent transform (phase 2) has happened.
    transformed: bool,
    /// Whether the list-3 swap (phase 3) has happened.
    enraged_list: bool,
    /// Whether Frenzy has been cast.
    frenzied: bool,
}

impl CreatureScript for VenoxisAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VenoxisAi::default();
        // Back to the troll-priest list on spawn / leash home. upstream: JustReachedHome +
        // the implicit phase-1 list.
        ctx.set_spell_list(SPELL_LIST_PHASE_1);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_DEATH, None);
        ctx.map_set_data(TYPE_VENOXIS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe resets his slot so Hakkar re-counts him among the living priests on the next pull.
        // upstream: `boss_venoxisAI::JustReachedHome` → `SetData(TYPE_VENOXIS, FAIL)`.
        ctx.map_set_data(TYPE_VENOXIS, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Phase 2: become the serpent at 50% health.
        if !self.transformed
            && ctx.health_pct() <= PHASE_2_HEALTH_PCT
            && ctx.cast(me, SPELL_SNAKE_FORM)
        {
            ctx.script_text(SAY_TRANSFORM, None);
            ctx.cast(me, SPELL_POISON_CLOUD); // an instant cloud on change
            ctx.cast_with_flags(
                None,
                SPELL_VIRULENT_POISON_PROC,
                cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
            );
            ctx.reset_threat();
            ctx.set_spell_list(SPELL_LIST_PHASE_2);
            self.transformed = true;
        }
        // Phase 3: the enraged serpent list at 25% health.
        if !self.enraged_list && ctx.health_pct() < PHASE_3_HEALTH_PCT {
            ctx.set_spell_list(SPELL_LIST_PHASE_3);
            self.enraged_list = true;
        }
        // Frenzy at 20% health.
        if !self.frenzied && ctx.health_pct() < FRENZY_HEALTH_PCT && ctx.cast(me, SPELL_FRENZY) {
            self.frenzied = true;
        }
    }
}

/// `TYPE_MARLI` — her encounter slot. upstream: zulgurub.h.
const TYPE_MARLI: u32 = 2;

// upstream: the `boss_marli` `enum` (script_texts ids + spells).
const SAY_MARLI_AGGRO: i32 = -1_309_005;
const SAY_MARLI_TRANSFORM: i32 = -1_309_006;
const SAY_MARLI_TRANSFORM_BACK: i32 = -1_309_025;
const SAY_MARLI_DEATH: i32 = -1_309_008;

/// Spawns her spiders from the egg objects, cast on aggro. A Mar'li wipe re-arms the eggs via
/// [`InstanceZulgurub::set_data`]`(TYPE_MARLI, FAIL)`, which respawns the `GO_SPIDER_EGG` objects.
/// upstream: `SPELL_HATCH_EGGS`.
const SPELL_HATCH_EGGS: u32 = 24_083;
/// The spider-form morph aura.
const SPELL_SPIDER_FORM: u32 = 24_084;
/// The revert-to-troll cast.
const SPELL_TRANSFORM_BACK: u32 = 24_085;
/// Her charge at a random player.
const SPELL_CHARGE: u32 = 22_911;
/// The spider-form web whose landing re-arms the charge. upstream: `SPELL_ENVELOPING_WEBS`.
const SPELL_ENVELOPING_WEBS: u32 = 24_110;

/// Her troll-form rotation. Mar'li's C++ `enum` mislabels these as `1450701`/`1450702` (a
/// copy-paste of Venoxis's list ids — an upstream bug that would make her cast Venoxis's spells on
/// every phase change); her real lists are `1451001`/`1451002`, per `creature_template.spelllist`.
const MARLI_LIST_TROLL: u32 = 1_451_001;
/// Her spider-form rotation.
const MARLI_LIST_SPIDER: u32 = 1_451_002;

/// The phase-toggle interval. upstream: `AddCombatAction(MARLI_PHASE_CHANGE, 60000u)`.
const MARLI_PHASE_MS: u32 = 60_000;
/// The charge re-arm delay after Enveloping Webs lands. upstream: `ResetCombatAction(.., 1000)`.
const MARLI_CHARGE_REARM_MS: u32 = 1_000;

/// upstream: `boss_marliAI`.
pub struct MarliAi {
    /// Time left until the next spider/troll toggle.
    phase_ms: u32,
    /// Charge schedule: `None` while disabled, `Some(ms)` once Enveloping Webs has armed it.
    charge_ms: Option<u32>,
    /// Whether she is currently the spider.
    spider_phase: bool,
}

impl Default for MarliAi {
    fn default() -> Self {
        MarliAi {
            phase_ms: MARLI_PHASE_MS,
            charge_ms: None,
            spider_phase: false,
        }
    }
}

impl CreatureScript for MarliAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MarliAi::default();
        ctx.set_spell_list(MARLI_LIST_TROLL);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_MARLI_AGGRO, None);
        let me = ctx.me();
        ctx.cast(me, SPELL_HATCH_EGGS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_MARLI_DEATH, None);
        ctx.map_set_data(TYPE_MARLI, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe re-arms the spider eggs (the instance respawns the hatched ones). upstream:
        // `JustReachedHome` → `SetData(TYPE_MARLI, FAIL)`.
        ctx.map_set_data(TYPE_MARLI, ENCOUNTER_FAIL);
    }

    fn spell_hit_target(&mut self, _ctx: &mut ScriptCtx<'_>, _target: ObjectGuid, spell: u32) {
        // Each web that lands re-arms the charge a second later. upstream: SpellHitTarget.
        if spell == SPELL_ENVELOPING_WEBS {
            self.charge_ms = Some(MARLI_CHARGE_REARM_MS);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // The 60-second spider/troll toggle.
        if self.phase_ms <= diff {
            if self.spider_phase {
                if ctx.cast(me, SPELL_TRANSFORM_BACK) {
                    ctx.script_text(SAY_MARLI_TRANSFORM_BACK, None);
                    ctx.remove_aura(SPELL_SPIDER_FORM);
                    ctx.set_spell_list(MARLI_LIST_TROLL);
                    self.spider_phase = false;
                    self.phase_ms = MARLI_PHASE_MS;
                }
            } else if ctx.cast(me, SPELL_SPIDER_FORM) {
                ctx.script_text(SAY_MARLI_TRANSFORM, None);
                ctx.reset_threat();
                ctx.set_spell_list(MARLI_LIST_SPIDER);
                self.spider_phase = true;
                self.phase_ms = MARLI_PHASE_MS;
            }
        } else {
            self.phase_ms -= diff;
        }
        // Charge a random player, once armed (and re-armed by each Enveloping Webs).
        if let Some(remaining) = self.charge_ms {
            if remaining <= diff {
                match ctx.random_player_attacker() {
                    Some(target) if ctx.cast(target, SPELL_CHARGE) => self.charge_ms = None,
                    // No valid player (or the cast was blocked): retry next tick.
                    _ => self.charge_ms = Some(0),
                }
            } else {
                self.charge_ms = Some(remaining - diff);
            }
        }
    }
}

// upstream: the `boss_renataki` `enum` (spells).
/// His Thousand Blades — a damage strike whose script effect fans triggered copies to nine players.
const SPELL_THOUSAND_BLADES: u32 = 24_649;
/// Vanish — applies his stealth aura (its duration is the vanish window) and signals the AI.
const SPELL_VANISH: u32 = 24_699;
/// The strike on the player he reappears beside. upstream: the Vanish Teleport aura's Trash cast.
const SPELL_RENATAKI_TRASH: u32 = 3_391;
/// Ambient spawn visuals. upstream: `JustRespawned`.
const SPELL_SPIRIT_PARTICLES: u32 = 18_951;
const SPELL_SPAWN_RED_LIGHTNING: u32 = 24_240;
/// How many other players Thousand Blades strikes. upstream: `selectedTargets.resize(9)`.
const THOUSAND_BLADES_MAX_TARGETS: usize = 9;

/// upstream: `boss_renatakiAI`.
#[derive(Default)]
pub struct RenatakiAi {
    /// Whether he is mid-vanish (suspended until his stealth aura lapses).
    vanishing: bool,
    /// The player he will reappear beside when the vanish ends.
    vanish_target: Option<ObjectGuid>,
}

impl CreatureScript for RenatakiAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.vanishing = false;
        self.vanish_target = None;
        ctx.set_combat_script(false);
        // Ambient spawn visuals (refreshing them on a reset is harmless). upstream: JustRespawned.
        let me = ctx.me();
        ctx.cast(me, SPELL_SPIRIT_PARTICLES);
        ctx.cast(me, SPELL_SPAWN_RED_LIGHTNING);
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // The list cast of Vanish has already applied his stealth aura; pick where to reappear and
        // suspend his AI until that aura runs out. upstream: RenatakiVanish → CUSTOM_A handler.
        if spell == SPELL_VANISH {
            self.vanish_target = ctx.random_player_attacker();
            self.vanishing = true;
            ctx.set_combat_script(true);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if !self.vanishing {
            return;
        }
        // Stay vanished until the stealth aura's own duration lapses (the upstream vanish timer).
        if ctx.has_aura(SPELL_VANISH) {
            return;
        }
        // Reappear next to the chosen player and strike. upstream: the Vanish Teleport + Trash.
        if let Some(target) = self.vanish_target
            && let Some((x, y, z, o)) = ctx.unit_position(target)
        {
            ctx.near_teleport(x, y, z, o);
            ctx.cast_triggered(target, SPELL_RENATAKI_TRASH);
        }
        ctx.set_combat_script(false);
        self.vanishing = false;
        self.vanish_target = None;
    }
}

/// Thousand Blades (24649) — its script effect (cast on the current victim by the list) fans a
/// triggered copy out to up to nine *other* players, each landing at once (`TRIGGERED_INSTANT_CAST`)
/// rather than after the spell's quarter-second cast time. The triggered copies' damage lands
/// through the normal effect path; their own script effect is guarded against re-entry by the
/// engine.
///
/// upstream: `spell_thousand_blades_renataki` (`ATTACKING_TARGET_ALL_SUITABLE` minus the current
/// target, shuffled and resized to nine; `TRIGGERED_OLD_TRIGGERED | TRIGGERED_INSTANT_CAST`).
pub struct ThousandBladesRenataki;

impl SpellScript for ThousandBladesRenataki {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let current = ctx.me();
        let mut targets: Vec<ObjectGuid> = ctx
            .player_attackers_of(caster)
            .into_iter()
            .filter(|&guid| guid != current)
            .collect();
        targets.shuffle(&mut rand::rng());
        targets.truncate(THOUSAND_BLADES_MAX_TARGETS);
        for target in targets {
            ctx.creature_cast_triggered_instant(caster, target, SPELL_THOUSAND_BLADES);
        }
    }
}

/// `TYPE_JEKLIK` — her encounter slot. upstream: zulgurub.h.
const TYPE_JEKLIK: u32 = 0;

// upstream: the `boss_jeklik` `enum` (script_texts ids + spells + npcs + spell-list ids).
const SAY_JEKLIK_AGGRO: i32 = -1_309_002;
const SAY_JEKLIK_RAIN_FIRE: i32 = -1_309_003;
const SAY_JEKLIK_SHRIEK: i32 = -1_309_026;
const SAY_JEKLIK_HEAL: i32 = -1_309_027;
const SAY_JEKLIK_DEATH: i32 = -1_309_004;

/// Her idle-mode green channeling visual, cast on reset. upstream: `SPELL_GREEN_CHANNELING`.
const SPELL_GREEN_CHANNELING: u32 = 13_540;
/// Her bat-form morph; she levitates while in it and flies up to the ledge on
/// [`ScriptCtx::fly_to_point`]. upstream: `SPELL_BAT_FORM`.
const SPELL_BAT_FORM: u32 = 23_966;
/// The morph back to troll form at 50%. upstream: `SPELL_TRANSFORM_VISUAL`.
const SPELL_JEKLIK_TRANSFORM: u32 = 24_085;
/// A Frenzied Bat roots itself on arrival. upstream: `SPELL_ROOT_SELF`.
const SPELL_ROOT_SELF: u32 = 23_973;
/// A Bat Rider drops Liquid Fire. upstream: `SPELL_LIQUID_FIRE`.
const SPELL_LIQUID_FIRE: u32 = 23_968;
/// The list cast that fans out Frenzied Bats (drives her shriek line). upstream:
/// `SPELL_SUMMON_FRENZIED_BATS`.
const SPELL_SUMMON_FRENZIED_BATS: u32 = 23_974;
/// Her troll-form heal (drives her heal line). upstream: `SPELL_GREATER_HEAL`.
const SPELL_GREATER_HEAL: u32 = 23_954;

/// The rooted bats that fan out in bat form. upstream: `NPC_FRENZIED_BAT`.
const NPC_FRENZIED_BAT: u32 = 14_965;
/// The bombing Bat Riders summoned in the bat-rider phase. upstream: `NPC_BAT_RIDER`.
const NPC_BAT_RIDER: u32 = 14_750;

/// Her bat-form rotation. upstream: `SPELL_LIST_PHASE_1`.
const JEKLIK_LIST_BAT: u32 = 1_451_701;
/// Her troll-form rotation. upstream: `SPELL_LIST_PHASE_2`.
const JEKLIK_LIST_TROLL: u32 = 1_451_702;

/// The troll-form transform threshold (50% health). upstream: `GetHealthPercent() < 50.f`.
const JEKLIK_PHASE_2_HEALTH_PCT: f32 = 0.50;
/// The bat-rider phase threshold (35% health). upstream: `GetHealthPercent() < 35.f`.
const JEKLIK_BATS_HEALTH_PCT: f32 = 0.35;

/// Where the two Bat Riders spawn. upstream: the `positions` vector in `JEKLIK_PHASE_BATS`.
const JEKLIK_BAT_RIDER_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-12_298.03, -1_368.506, 145.3976, 4.799_655),
    (-12_301.69, -1_371.292, 145.0924, 4.747_295),
];
/// The `creature_movement_template` path the riders bank into to sweep the chamber raining fire,
/// authored in migration `0072` (entry 14750 has no path data upstream). upstream:
/// `bat->GetMotionMaster()->MovePath(1)`.
const JEKLIK_BAT_RIDER_PATH_ID: u32 = 1;

/// The ledge point she flies up to in bat form (an airborne spline). upstream: the aggro
/// `MovePoint(1, …)` after `SetLevitate(true)` / `SetWalk(false)`.
const JEKLIK_FLY_UP_POINT: (f32, f32, f32) = (-12_281.58, -1_392.84, 146.1);
/// The point id she reports when she reaches the ledge (any non-zero id resumes the chase).
/// upstream: the `MovePoint` point id (1).
const JEKLIK_FLY_UP_POINT_ID: u32 = 1;
/// How long the first Bat Rider idles before dropping its Liquid Fire. upstream:
/// `ResetTimer(JEKLIK_DELAYED_BAT, 15000)`.
const JEKLIK_DELAYED_BAT_MS: u32 = 15_000;

/// upstream: `boss_jeklikAI`. Her bat-form / troll-form rotations are the data-driven lists; the
/// script owns the phase swap, the summoned-add behaviour, and the bat-rider phase.
#[derive(Default)]
pub struct JeklikAi {
    /// Whether she has landed into troll form (phase 2).
    troll_form: bool,
    /// Whether the bat-rider bombing phase has fired.
    bats_done: bool,
    /// The first Bat Rider awaiting its delayed Liquid Fire: `Some((guid, ms_left))` while it idles.
    /// upstream: `m_delayedBat` + the `JEKLIK_DELAYED_BAT` custom action.
    delayed_bat: Option<(ObjectGuid, u32)>,
}

impl CreatureScript for JeklikAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = JeklikAi::default();
        ctx.set_spell_list(JEKLIK_LIST_BAT);
        // Idle on the ledge: the green channeling visual, and no chase until she has flown up.
        // upstream: Reset — `DoCastSpellIfCan(SPELL_GREEN_CHANNELING)` + `SetCombatMovement(false)`.
        let me = ctx.me();
        ctx.cast(me, SPELL_GREEN_CHANNELING);
        ctx.set_combat_movement(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_JEKLIK_AGGRO, None);
        let me = ctx.me();
        // Bat form, then fly up off the ledge (an airborne spline); the chase resumes when she lands
        // on a player (`on_movement_inform`). upstream: `SetLevitate(true)` / `SetWalk(false)` +
        // `MovePoint(1, …)` after `SPELL_BAT_FORM`.
        if ctx.cast(me, SPELL_BAT_FORM) {
            ctx.set_levitate(true);
            ctx.set_walk(false);
            let (x, y, z) = JEKLIK_FLY_UP_POINT;
            ctx.fly_to_point(x, y, z, JEKLIK_FLY_UP_POINT_ID);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_JEKLIK_DEATH, None);
        ctx.map_set_data(TYPE_JEKLIK, ENCOUNTER_DONE);
        ctx.despawn_summons();
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // She overrides the pathfinder: blink straight back to her spawn point before the run
        // home. upstream: `EnterEvadeMode` — `GetRespawnCoord` + `NearTeleportTo`, then
        // `ScriptedAI::EnterEvadeMode()`.
        if let Some((x, y, z, o)) = ctx.respawn_coord() {
            ctx.near_teleport(x, y, z, o);
        }
        // A wipe despawns her riders and resets her slot. upstream: `JustReachedHome` →
        // `DoDespawnBombRiders` + `SetData(TYPE_JEKLIK, FAIL)`.
        ctx.despawn_summons();
        ctx.map_set_data(TYPE_JEKLIK, ENCOUNTER_FAIL);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // She has flown up to the ledge — resume the chase. upstream: MovementInform → its
        // `SetCombatMovement(true)` + `DoStartMovement`.
        if move_type == world_core::scripts::POINT_MOTION_TYPE && point_id != 0 {
            ctx.set_combat_movement(true);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Both kinds of summon levitate and hover. upstream: JustSummoned — `SetLevitate(true)` +
        // `SetHover(true)`.
        if matches!(entry, NPC_FRENZIED_BAT | NPC_BAT_RIDER) {
            ctx.set_creature_levitate(summon, true);
        }
        match entry {
            NPC_FRENZIED_BAT => {
                // The bat roots in place and tears into a random raider. upstream: JustSummoned.
                ctx.set_summon_hover(summon, true);
                ctx.creature_cast(summon, summon, SPELL_ROOT_SELF);
                if let Some(target) = ctx.random_attacker() {
                    ctx.start_attack(summon, target);
                }
            }
            NPC_BAT_RIDER => {
                // The rider exists only to rain Liquid Fire — untargetable and passive. The fire (and
                // the upstream bombing flight path) is driven from the phase-bats logic so the first
                // of the pair can wait 15s. upstream: JustSummoned (`UNINTERACTIBLE` + the list push).
                ctx.set_summon_hover(summon, true);
                ctx.set_unit_flag_on(summon, UNIT_FLAG_UNINTERACTIBLE, true);
            }
            _ => {}
        }
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        if spell == SPELL_SUMMON_FRENZIED_BATS {
            ctx.script_text(SAY_JEKLIK_SHRIEK, None);
        } else if spell == SPELL_GREATER_HEAL {
            ctx.script_text(SAY_JEKLIK_HEAL, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The first Bat Rider's delayed Liquid Fire and bombing run (it idles 15s after spawning).
        // A custom action, so it ticks in and out of combat alike. upstream: the
        // `JEKLIK_DELAYED_BAT` action (`CastSpell(SPELL_LIQUID_FIRE)` + `MovePath(1)`).
        if let Some((bat, remaining)) = self.delayed_bat {
            if remaining <= diff {
                ctx.creature_cast_triggered_untargeted(bat, SPELL_LIQUID_FIRE);
                ctx.creature_move_path(bat, JEKLIK_BAT_RIDER_PATH_ID);
                self.delayed_bat = None;
            } else {
                self.delayed_bat = Some((bat, remaining - diff));
            }
        }
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Land into troll form at 50% health.
        if !self.troll_form
            && ctx.health_pct() < JEKLIK_PHASE_2_HEALTH_PCT
            && ctx.cast(me, SPELL_JEKLIK_TRANSFORM)
        {
            // upstream: `RemoveAurasDueToSpell(SPELL_BAT_FORM)` + `SetLevitate(false)` +
            // `DoResetThreat()` + `SetSpellList(SPELL_LIST_PHASE_2)`.
            ctx.remove_aura(SPELL_BAT_FORM);
            ctx.set_levitate(false);
            ctx.reset_threat();
            ctx.set_spell_list(JEKLIK_LIST_TROLL);
            self.troll_form = true;
        }
        // Send in the two bombing Bat Riders at 35% health. The second banks into the bombing flight
        // path (`MovePath(1)`, authored in migration `0072`) at once, the first 15 s later, so they
        // sweep the chamber staggered as they rain fire. upstream: the `JEKLIK_PHASE_BATS` summons.
        if !self.bats_done && ctx.health_pct() < JEKLIK_BATS_HEALTH_PCT {
            // The first rider idles where it lands, then drops its fire and banks into the path
            // 15s later (see the delayed timer above). upstream: the `pos1` rider's `MoveIdle()`.
            let (x0, y0, z0, o0) = JEKLIK_BAT_RIDER_SPAWNS[0];
            let delayed = ctx.summon_at(
                NPC_BAT_RIDER,
                (x0, y0, z0, o0),
                TempSpawn::dead(),
                None,
                None,
            );
            self.delayed_bat = Some((delayed, JEKLIK_DELAYED_BAT_MS));
            // The second rider drops its fire immediately. upstream: the `pos2` rider's
            // `CastSpell(SPELL_LIQUID_FIRE, TRIGGERED_OLD_TRIGGERED)`.
            let (x1, y1, z1, o1) = JEKLIK_BAT_RIDER_SPAWNS[1];
            let rider = ctx.summon_on_path(
                NPC_BAT_RIDER,
                (x1, y1, z1, o1),
                TempSpawn::dead(),
                JEKLIK_BAT_RIDER_PATH_ID,
            );
            ctx.creature_cast_triggered_untargeted(rider, SPELL_LIQUID_FIRE);
            ctx.script_text(SAY_JEKLIK_RAIN_FIRE, None);
            self.bats_done = true;
        }
    }
}

// ── npc_gurubashi_bat_rider (Jeklik's bat-rider adds) ────────────────────────────────────────────
// upstream: zulgurub/boss_jeklik.cpp npc_gurubashi_bat_rider. Thrash on spawn; below 40% health it
// blows itself up with Unstable Concoction. A normal-spawned rider opens with Demoralizing Shout and
// becomes targetable on pull; one summoned by Jeklik (to drop Liquid Fire) stays passive and never
// engages.

const SPELL_BAT_RIDER_THRASH: u32 = 8_876;
const SPELL_DEMORALIZING_SHOUT: u32 = 23_511;
const SPELL_UNSTABLE_CONCOCTION: u32 = 24_024;
const SAY_SELF_DETONATE: i32 = -1_309_028;
/// `REACT_PASSIVE`. upstream: CreatureAI.h.
const REACT_PASSIVE: u8 = 0;
/// It self-detonates below this health fraction. upstream: the `GetHealthPercent() < 40.0f` check.
const BAT_RIDER_DETONATE_PCT: f32 = 0.40;

/// upstream: `npc_gurubashi_bat_riderAI`.
#[derive(Default)]
pub struct BatRiderAi {
    /// Whether it has self-detonated (the one-shot sub-40% concoction). upstream: the disabled
    /// `BAT_RIDER_UNSTABLE_CONCOCTION` action.
    detonated: bool,
}

impl CreatureScript for BatRiderAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.detonated = false;
        // A rider summoned by Jeklik only drops Liquid Fire — it never engages. upstream: the
        // `IsTemporarySummon()` → REACT_PASSIVE branch.
        if ctx.summoner().is_some() {
            ctx.set_react_state(REACT_PASSIVE);
        }
        ctx.cast_with_flags(
            None,
            SPELL_BAT_RIDER_THRASH,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // A summoned rider stays out of the fight. upstream: the `if (m_bIsSummon) return;` guard.
        if ctx.summoner().is_some() {
            return;
        }
        let me = ctx.me();
        ctx.cast(me, SPELL_DEMORALIZING_SHOUT);
        // A normal rider becomes targetable on pull. upstream: RemoveFlag(UNIT_FLAG_UNINTERACTIBLE).
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // Below 40% health it blows itself up — once. The health gate doubles as the combat gate (it
        // only drops that low while being fought). upstream: BAT_RIDER_UNSTABLE_CONCOCTION.
        if !self.detonated && ctx.health_pct() < BAT_RIDER_DETONATE_PCT {
            let me = ctx.me();
            if ctx.cast(me, SPELL_UNSTABLE_CONCOCTION) {
                ctx.script_text(SAY_SELF_DETONATE, None);
                self.detonated = true;
            }
        }
    }
}

// ── npc_soulflayer (Zul'Gurub trash) ─────────────────────────────────────────────────────────────
// upstream: zulgurubScripts.cpp npc_soulflayer. A two-headed troll-beast with a loadout rolled on
// spawn: a CC (Fear xor Knockdown) and a buff (Enrage / Frenzy / Thrash; Thrash is a passive cast on
// spawn). It Soul-Taps a random foe, breathes Lightning on its tank, periodically CCs the tank, and
// (when its buff is Enrage/Frenzy) fires it once below 30% health.

const SPELL_SOUL_TAP: u32 = 24_619;
const SPELL_LIGHTNING_BREATH: u32 = 20_543;
const SPELL_SOULFLAYER_THRASH: u32 = 8_876;
const SPELL_SOULFLAYER_KNOCKDOWN: u32 = 20_276;
const SPELL_SOULFLAYER_FEAR: u32 = 22_678;
const SPELL_SOULFLAYER_FRENZY: u32 = 28_371;
const SPELL_SOULFLAYER_ENRAGE: u32 = 8_269;
const SOULFLAYER_BUFF_PCT: f32 = 0.30;

/// upstream: `npc_soulflayerAI`.
pub struct SoulflayerAi {
    /// The rolled crowd-control (Fear or Knockdown). upstream: `m_uiRandomCcAbility`.
    cc_spell: u32,
    /// The rolled buff (Enrage / Frenzy / Thrash). upstream: `m_uiRandomBuffAbility`.
    buff_spell: u32,
    /// Whether the sub-30% Enrage/Frenzy has fired (Thrash is a passive, handled on spawn).
    buff_done: bool,
    soul_tap_ms: u32,
    lightning_ms: u32,
    cc_ms: u32,
}

impl Default for SoulflayerAi {
    fn default() -> Self {
        SoulflayerAi {
            cc_spell: SPELL_SOULFLAYER_FEAR,
            buff_spell: SPELL_SOULFLAYER_THRASH,
            buff_done: false,
            soul_tap_ms: 0,
            lightning_ms: 0,
            cc_ms: 0,
        }
    }
}

impl CreatureScript for SoulflayerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Roll a fresh loadout. upstream: the `JustRespawned` picks + the `Reset` timers (the nested
        // ranges keep the openers staggered).
        self.cc_spell = if urand(0, 1) == 0 {
            SPELL_SOULFLAYER_FEAR
        } else {
            SPELL_SOULFLAYER_KNOCKDOWN
        };
        self.buff_spell = match urand(0, 2) {
            0 => SPELL_SOULFLAYER_ENRAGE,
            1 => SPELL_SOULFLAYER_FRENZY,
            _ => SPELL_SOULFLAYER_THRASH,
        };
        self.buff_done = false;
        self.cc_ms = urand(2_000, 5_000);
        self.soul_tap_ms = urand(self.cc_ms, 7_000);
        self.lightning_ms = urand(self.soul_tap_ms, 9_000);
        // Thrash is a passive self-buff applied immediately.
        if self.buff_spell == SPELL_SOULFLAYER_THRASH {
            ctx.cast_with_flags(
                Some(ctx.me()),
                SPELL_SOULFLAYER_THRASH,
                cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
            );
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        // Soul Tap on a random foe.
        if self.soul_tap_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SOUL_TAP)
            {
                self.soul_tap_ms = urand(10_000, 15_000);
            }
        } else {
            self.soul_tap_ms -= diff;
        }
        // Lightning Breath on the tank.
        if self.lightning_ms <= diff {
            if ctx.cast(victim, SPELL_LIGHTNING_BREATH) {
                self.lightning_ms = urand(10_000, 15_000);
            }
        } else {
            self.lightning_ms -= diff;
        }
        // The rolled CC on the tank.
        if self.cc_ms <= diff {
            if ctx.cast(victim, self.cc_spell) {
                self.cc_ms = urand(8_000, 10_000);
            }
        } else {
            self.cc_ms -= diff;
        }
        // The rolled HP buff (Enrage/Frenzy) once below 30%.
        if self.buff_spell != SPELL_SOULFLAYER_THRASH
            && !self.buff_done
            && ctx.health_pct() <= SOULFLAYER_BUFF_PCT
            && ctx.cast(victim, self.buff_spell)
        {
            self.buff_done = true;
        }
    }
}

// ── zulgurubScripts.cpp spell / aura scripts ────────────────────────────────────────────────────
// upstream: zulgurubScripts.cpp `SummonNightmareIllusion` / `DelusionsOfJindo` /
// `SummonShadeOfJindo` / `WyvernStingAura` (the `AddSC_zulgurub` spell-script registrations).

/// The first of the two extra guardian summons the main Summon Nightmare Illusions cast fans out.
/// upstream: `SPELL_SUMMON_ILLUSION_1` (24681).
const SPELL_SUMMON_ILLUSION_1: u32 = 24_681;
/// The second extra guardian summon. upstream: `SPELL_SUMMON_ILLUSION_3` (24729).
const SPELL_SUMMON_ILLUSION_3: u32 = 24_729;

/// Summon Nightmare Illusions (24728) — Hazza'rah's list cast carries one Nightmare Illusion
/// (15163) guardian summon of its own; its script effect makes him cast the other two summon
/// spells alongside it, so each Sleep phase raises THREE illusions.
///
/// upstream: `SummonNightmareIllusion` (`spell_summon_nightmare_illusion_hazzarah`) — the
/// `OnEffectExecute` at `EFFECT_INDEX_1` casting 24681 + 24729 `TRIGGERED_OLD_TRIGGERED`.
pub struct SummonNightmareIllusion;

impl SpellScript for SummonNightmareIllusion {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.creature_cast_triggered_untargeted(caster, SPELL_SUMMON_ILLUSION_1);
        ctx.creature_cast_triggered_untargeted(caster, SPELL_SUMMON_ILLUSION_3);
    }
}

/// The wild-summon spell Delusions of Jin'do triggers (its only effect is the 14986 summon —
/// the follow-up exists solely in the script). upstream: the hardcoded `24308`.
const SPELL_SUMMON_SHADE_OF_JINDO: u32 = 24_308;

/// Delusions of Jin'do (24306) — each raider the curse reaches makes Jin'do summon a Shade of
/// Jin'do (14986): once the curse has landed on him, or as it is resisted — upstream's `OnHit`
/// ignores `missInfo`, so both [`SpellScript::on_hit`] and its miss half
/// [`SpellScript::on_miss`] summon.
///
/// upstream: `zulgurubScripts.cpp` `DelusionsOfJindo` (`spell_delusions_of_jindo`) — `OnHit`
/// casting 24308 `TRIGGERED_OLD_TRIGGERED` from the caster (:159-166)
pub struct DelusionsOfJindo;

impl DelusionsOfJindo {
    /// upstream: `caster->CastSpell(nullptr, 24308, TRIGGERED_OLD_TRIGGERED)`.
    fn summon_shade(ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.creature_cast_triggered_untargeted(caster, SPELL_SUMMON_SHADE_OF_JINDO);
    }
}

impl SpellScript for DelusionsOfJindo {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        Self::summon_shade(ctx, caster);
    }

    fn on_miss(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        _miss: world_core::spells::SpellMiss,
    ) {
        Self::summon_shade(ctx, caster);
    }
}

/// The Shade's random-aggro opener: one resolved enemy in 12 yd is slammed with a million threat
/// (the engine's `RandomAggro1000000` world script is bound to it). upstream: the hardcoded `23878`.
const SPELL_SHADE_RANDOM_AGGRO: u32 = 23_878;
/// The Shade's ghostly visual dummy, self-applied. upstream: the hardcoded `24313`.
const SPELL_SHADE_VISUAL: u32 = 24_313;

/// A fresh Shade of Jin'do (14986) opens with its million-threat random aggro and its shade
/// visual. Ported as the summon's *own* entry-bound AI (the wild-summon path has no `on_summon`
/// seam — the Umi's Yeti precedent); its invisibility passive (24307) stays with `EventAI` row
/// 1498601 (upstream casts it in both places; keep one) and Shadow Shock with row 1498602.
/// `reset` re-fires on an evade: out of combat 23878 resolves no targets and the visual
/// re-apply is idempotent, so no once-guard is needed.
///
/// upstream: `SummonShadeOfJindo` (`spell_summon_shade_of_jindo`) — `OnSummon` on 24308 making
/// the summon cast 24307 + 23878 + 24313 `TRIGGERED_NONE`.
pub struct ShadeOfJindoAi;

impl CreatureScript for ShadeOfJindoAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        ctx.cast(me, SPELL_SHADE_RANDOM_AGGRO);
        ctx.cast(me, SPELL_SHADE_VISUAL);
    }
}

/// The damage `DoT` the trash Wyvern Sting's sleep hands over when it wears off. upstream: the
/// hardcoded `24336` ("Wyvern Sting Dot").
const SPELL_WYVERN_STING_DOT: u32 = 24_336;

/// Wyvern Sting (24335, Hakkari Shadow Hunter trash) — when the sleep expires on its own the
/// caster lands the 24336 damage `DoT` on the sleeper. Unlike Huhuran's twin (26180), an early
/// dispel or a death hands over nothing (upstream gates on `AURA_REMOVE_BY_EXPIRE` only).
///
/// upstream: `WyvernStingAura` (`spell_wyvern_sting_aura`).
pub struct WyvernSting;

impl AuraScript for WyvernSting {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        if mode != AuraRemoveMode::Expire {
            return;
        }
        let me = ctx.me();
        ctx.creature_cast_triggered(caster, me, SPELL_WYVERN_STING_DOT);
    }
}

// ── Hakkar ──────────────────────────────────────────────────────────────────────────────────────
// upstream: the `boss_hakkar` `enum` (script_texts ids + spells).

/// His aggro line. upstream: `SAY_AGGRO`.
const SAY_HAKKAR_AGGRO: i32 = -1_309_020;

/// Self-buff granting an extra melee swing, applied on spawn. upstream: `SPELL_DOUBLE_ATTACK`.
const SPELL_DOUBLE_ATTACK: u32 = 19_818;
/// The per-living-priest power stack (aura 79 `MOD_DAMAGE_PERCENT_DONE` + a health rider, stack
/// amount 5 — the just-built aura stacking subsystem). upstream: `SPELL_HAKKAR_POWER`.
const SPELL_HAKKAR_POWER: u32 = 24_692;
/// The script effect that sheds one Power stack, cast by the instance on each priest's death.
/// upstream: `SPELL_HAKKAR_POWER_DOWN`.
const SPELL_HAKKAR_POWER_DOWN: u32 = 24_693;
/// His low-health enrage. His spell list parks it behind a 100-minute timer; upstream wipes that
/// cooldown at 5% health so it fires (we cast it once instead). upstream: `SPELL_ENRAGE`.
const SPELL_HAKKAR_ENRAGE: u32 = 24_318;
/// The Blood Siphon drain a struck target casts back on Hakkar. upstream: the `24322` branch.
const SPELL_BLOOD_SIPHON_BACK: u32 = 24_322;
/// The stronger drain used when the target carries 24321. upstream: the `24323` branch.
const SPELL_BLOOD_SIPHON_BACK_STRONG: u32 = 24_323;
/// The aura whose presence on a struck target upgrades the drain. upstream: the `HasAura(24321)`.
const SPELL_BLOOD_SIPHON_MARK: u32 = 24_321;

/// The number of High Priest encounter slots that feed Hakkar's Power stacks. upstream:
/// `MAX_PRIESTS`.
const MAX_PRIESTS: u32 = 5;
/// The enrage threshold (5% health). upstream: `GetHealthPercent() < 5.f`.
const HAKKAR_ENRAGE_HEALTH_PCT: f32 = 0.05;

/// upstream: `boss_hakkarAI` (a `CombatAI` — his rotation is the data-driven spell list 1483401, so
/// the script owns only the spawn buffs, the Power-stack init, the aggro line, and the low-HP enrage).
#[derive(Default)]
pub struct HakkarAi {
    /// Whether the sub-5% enrage has fired.
    enraged: bool,
}

impl HakkarAi {
    /// Re-derives Hakkar's Power stacks from the instance: one stack per still-living High Priest
    /// (a slot that is not yet `DONE`). upstream: `boss_hakkarAI::InitiateHakkarPowerStacks`.
    fn initiate_power_stacks(ctx: &mut ScriptCtx<'_>) {
        ctx.remove_aura(SPELL_HAKKAR_POWER);
        for slot in 0..MAX_PRIESTS {
            if ctx.map_get_data(slot) != ENCOUNTER_DONE {
                // Triggered so each application lands without a GCD gate; the stacking apply
                // increments the stack count (cap 5). upstream: `CastSpell(.., TRIGGERED_NONE)`.
                ctx.cast_triggered_untargeted(SPELL_HAKKAR_POWER);
            }
        }
    }
}

impl CreatureScript for HakkarAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.enraged = false;
        // CAST_TRIGGERED | CAST_AURA_NOT_PRESENT: apply the extra-swing buff once.
        if !ctx.has_aura(SPELL_DOUBLE_ATTACK) {
            ctx.cast_triggered_untargeted(SPELL_DOUBLE_ATTACK);
        }
        Self::initiate_power_stacks(ctx);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_HAKKAR_AGGRO, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Enrage near death (the list's own Enrage is parked behind a 100-minute timer upstream;
        // wiping its cooldown at 5% is what lets it fire).
        if !self.enraged && ctx.health_pct() < HAKKAR_ENRAGE_HEALTH_PCT {
            let me = ctx.me();
            if ctx.cast(me, SPELL_HAKKAR_ENRAGE) {
                self.enraged = true;
            }
        }
    }
}

/// Hakkar Power Down (24693) — its script effect sheds one stack of Hakkar Power from the target
/// (Hakkar himself; the instance casts it on him at each High Priest's death).
///
/// upstream: `HakkarPowerDown::OnEffectExecute` (`spell_hakkar_power_down`).
pub struct HakkarPowerDown;

impl SpellScript for HakkarPowerDown {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the spell's unit target; `has_aura`/`remove_aura_stack` act on it.
        if ctx.has_aura(SPELL_HAKKAR_POWER) {
            ctx.remove_aura_stack(SPELL_HAKKAR_POWER);
        }
    }
}

/// Blood Siphon (24324) — its script effect makes each struck target drain health back into Hakkar
/// (the stronger 24323 if the target carries 24321, else 24322).
///
/// upstream: `BloodSiphon::OnEffectExecute` (`spell_hakkar_blood_siphon`).
pub struct BloodSiphon;

impl SpellScript for BloodSiphon {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        let back = if ctx.has_aura(SPELL_BLOOD_SIPHON_MARK) {
            SPELL_BLOOD_SIPHON_BACK_STRONG
        } else {
            SPELL_BLOOD_SIPHON_BACK
        };
        ctx.creature_cast_triggered(target, caster, back);
    }
}

// ── instance_zulgurub ─────────────────────────────────────────────────────────────────────────--
// upstream: zulgurub.h / zulgurub.cpp (`instance_zulgurub`).

/// Hakkar's creature entry. upstream: `NPC_HAKKAR`.
const NPC_HAKKAR: u32 = 14_834;

/// The instance-entrance area trigger (Hakkar's protect-the-priests yell). upstream: `AREATRIGGER_ENTER`.
const AREATRIGGER_ENTER: u32 = 3_958;
/// The altar area trigger (Hakkar's minion-destroyed yell). upstream: `AREATRIGGER_ALTAR`.
const AREATRIGGER_ALTAR: u32 = 3_960;
/// Hakkar's yell when a player first enters. upstream: `SAY_HAKKAR_PROTECT`.
const SAY_HAKKAR_PROTECT: i32 = -1_309_023;
/// Hakkar's yell at the altar. upstream: `SAY_MINION_DESTROY`.
const SAY_MINION_DESTROY: i32 = -1_309_022;
/// Zealot Lor'Khan's creature entry (a Thekal add). upstream: `NPC_LORKHAN`.
const NPC_LORKHAN: u32 = 11_347;
/// Zealot Zath's creature entry (a Thekal add). upstream: `NPC_ZATH`.
const NPC_ZATH: u32 = 11_348;

/// `TYPE_THEKAL` — his encounter slot. upstream: zulgurub.h.
const TYPE_THEKAL: u32 = 3;
/// `TYPE_ARLOKK` — her encounter slot. upstream: zulgurub.h.
const TYPE_ARLOKK: u32 = 4;
/// `TYPE_LORKHAN` — his encounter slot (a non-priest slot: stored, never sheds a Power stack).
/// upstream: zulgurub.h.
const TYPE_LORKHAN: u32 = 6;
/// `TYPE_ZATH` — his encounter slot (a non-priest slot). upstream: zulgurub.h.
const TYPE_ZATH: u32 = 7;
/// `TYPE_OHGAN` — Mandokir's encounter slot (named for his raptor; `SPECIAL` triggers his descent).
/// upstream: zulgurub.h.
const TYPE_OHGAN: u32 = 5;
/// The number of encounter slots. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 8;

/// Bloodlord Mandokir's creature entry. upstream: `NPC_BLOODLORD_MANDOKIR`.
const NPC_MANDOKIR: u32 = 11_382;
/// The point id Mandokir's movement-inform reports when he reaches the floor. upstream:
/// `POINT_DOWNSTAIRS`.
const POINT_DOWNSTAIRS: u32 = 1;
/// Where Mandokir walks when his event starts (off his perch). upstream: `aMandokirDownstairsPos`.
const MANDOKIR_DOWNSTAIRS: (f32, f32, f32) = (-12_196.3, -1_948.37, 130.31);

/// The Forcefield gameobject sealing Arlokk's chamber while she is engaged. upstream: `GO_FORCEFIELD`.
const GO_FORCEFIELD: u32 = 180_497;
/// The Gong of Bethekk gameobject (re-armed if Arlokk's encounter is wiped). upstream: `GO_GONG_OF_BETHEKK`.
const GO_GONG_OF_BETHEKK: u32 = 180_526;
/// Mar'li's spider eggs — re-armed if her encounter is wiped. upstream: `GO_SPIDER_EGG`.
const GO_SPIDER_EGG: u32 = 179_985;
/// The respawn time a wipe hands the re-armed eggs and gong before respawning them (both are
/// spawned by default, so only their pending respawn is pulled forward). upstream:
/// `SetRespawnTime(2 * DAY)` + `Respawn()` in the `TYPE_MARLI` / `TYPE_ARLOKK` FAIL arms.
const REARM_SECS: u32 = 2 * 24 * 60 * 60;
/// The Zul'Gurub panther trigger entry — the spots Arlokk's Zulian Prowlers spawn from. upstream:
/// `NPC_PANTHER_TRIGGER`.
const NPC_PANTHER_TRIGGER: u32 = 15_091;
/// Panther triggers south of this Y are the "left" group, the rest "right". upstream:
/// `creature->GetPositionY() < -1626`.
const PANTHER_Y_SPLIT: f32 = -1626.0;
/// `select_guid` kind: a random left panther trigger. upstream: `SelectRandomPantherTrigger(true)`.
const PANTHER_LEFT: u32 = 0;
/// `select_guid` kind: a random right panther trigger. upstream: `SelectRandomPantherTrigger(false)`.
const PANTHER_RIGHT: u32 = 1;

/// upstream: `instance_zulgurub` (the map-309 `ScriptedInstance`). The Power-stack chain is live:
/// each High Priest's death (slot → `DONE`) makes the stored Hakkar shed one Power stack, lowering
/// his health and damage. The other branches of the upstream `SetData` (Arlokk's forcefield,
/// Mar'li/Arlokk wipe respawns, Mandokir's descent) are sequenced with those bosses and the absent
/// evade hook — see the module docs.
#[derive(Default)]
pub struct InstanceZulgurub {
    /// The eight encounter states, indexed by `TYPE_*`. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Hakkar's guid, captured on spawn. upstream: `m_npcEntryGuidStore[NPC_HAKKAR]`.
    hakkar: Option<ObjectGuid>,
    /// Zealot Lor'Khan's guid (a Thekal add — despawned when Thekal dies). upstream:
    /// `m_npcEntryGuidStore[NPC_LORKHAN]`.
    lorkhan: Option<ObjectGuid>,
    /// Zealot Zath's guid (a Thekal add). upstream: `m_npcEntryGuidStore[NPC_ZATH]`.
    zath: Option<ObjectGuid>,
    /// Bloodlord Mandokir's guid (sent downstairs when his event starts). upstream:
    /// `m_npcEntryGuidStore[NPC_BLOODLORD_MANDOKIR]`.
    mandokir: Option<ObjectGuid>,
    /// The "left" panther triggers (Y < -1626) Arlokk picks from to spawn prowlers. upstream:
    /// `m_lLeftPantherTriggerGUIDList`.
    left_panthers: Vec<ObjectGuid>,
    /// The "right" panther triggers. upstream: `m_lRightPantherTriggerGUIDList`.
    right_panthers: Vec<ObjectGuid>,
    /// Whether Hakkar's entrance yell has fired. upstream: `m_bHasIntroYelled`.
    intro_yelled: bool,
    /// Whether Hakkar's altar yell has fired. upstream: `m_bHasAltarYelled`.
    altar_yelled: bool,
    /// Effects queued for the map to drain after a hook.
    pending: Vec<MapEffect>,
}

impl InstanceZulgurub {
    /// Each time a High Priest dies, the living Hakkar sheds one Power stack (lowering his HP).
    /// upstream: `instance_zulgurub::RemoveHakkarPowerStack`.
    fn remove_hakkar_power_stack(&mut self) {
        if let Some(hakkar) = self.hakkar {
            self.pending.push(MapEffect::CreatureCastSpell {
                caster: hakkar,
                target: hakkar,
                spell: SPELL_HAKKAR_POWER_DOWN,
            });
        }
    }
}

impl MapScript for InstanceZulgurub {
    fn set_data(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
        match kind {
            // The High Priests: a death (DONE) sheds one of Hakkar's Power stacks. (Arlokk also
            // sheds one, but is handled below for her forcefield.)
            TYPE_JEKLIK | TYPE_VENOXIS | TYPE_MARLI | TYPE_THEKAL if value == ENCOUNTER_DONE => {
                self.remove_hakkar_power_stack();
                // Thekal's death also clears his two Zealot adds. upstream:
                // `boss_thekalAI::JustDied` ForcedDespawn on Lor'Khan + Zath (the death emote is a
                // broadcast-text flavour line, sequenced).
                if kind == TYPE_THEKAL {
                    for add in [self.lorkhan, self.zath].into_iter().flatten() {
                        self.pending.push(MapEffect::ForcedDespawnCreature(add));
                    }
                }
            }
            // A Mar'li wipe re-arms her spider eggs so the raid can pull again. upstream:
            // `SetData(TYPE_MARLI, FAIL)` respawning the `m_lSpiderEggGUIDList` objects.
            TYPE_MARLI if value == ENCOUNTER_FAIL => {
                self.pending.push(MapEffect::RespawnGameObject {
                    entry: GO_SPIDER_EGG,
                    despawn_secs: REARM_SECS,
                });
            }
            // Arlokk's forcefield seals her chamber while she is engaged; her death opens it and
            // sheds a Power stack. upstream: `SetData(TYPE_ARLOKK)` — `DoUseOpenableObject` on the
            // forcefield + `RemoveHakkarPowerStack`; a wipe (FAIL) also re-arms the gong.
            TYPE_ARLOKK => match value {
                ENCOUNTER_IN_PROGRESS => self.pending.push(MapEffect::SetDoorOpen {
                    entry: GO_FORCEFIELD,
                    open: false,
                }),
                ENCOUNTER_FAIL => {
                    // Open the chamber and re-arm the gong so the raid can pull again.
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_FORCEFIELD,
                        open: true,
                    });
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_GONG_OF_BETHEKK,
                        despawn_secs: REARM_SECS,
                    });
                }
                ENCOUNTER_DONE => {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_FORCEFIELD,
                        open: true,
                    });
                    self.remove_hakkar_power_stack();
                }
                _ => {}
            },
            // Mandokir's event starts (a Vilebranch Speaker died, ACID-set via EventAI): run him
            // off his perch to the floor, where his movement-inform makes him attackable. upstream:
            // `SetData(TYPE_OHGAN, SPECIAL)` → `SetWalk(false)` + `MovePoint(POINT_DOWNSTAIRS,
            // aMandokirDownstairsPos)`.
            TYPE_OHGAN if value == ENCOUNTER_SPECIAL => {
                if let Some(mandokir) = self.mandokir {
                    let (x, y, z) = MANDOKIR_DOWNSTAIRS;
                    self.pending.push(MapEffect::SetCreatureWalk {
                        guid: mandokir,
                        walk: false,
                    });
                    self.pending.push(MapEffect::CreatureMoveToPoint {
                        guid: mandokir,
                        x,
                        y,
                        z,
                        point_id: POINT_DOWNSTAIRS,
                    });
                }
            }
            // TYPE_LORKHAN / TYPE_ZATH and the non-DONE priest transitions only store the slot
            // (done above). The Mar'li-wipe egg respawn is sequenced with the evade hook.
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn on_creature_create(
        &mut self,
        entry: u32,
        guid: ObjectGuid,
        position: world_core::entities::Position,
    ) {
        // Remember the actors a later hook reaches: Hakkar (a priest death drives his Power-down
        // cast), Thekal's two Zealot adds (despawned when Thekal dies), Mandokir (his descent), and
        // the panther triggers split left/right by their Y (Arlokk's prowler spawns). upstream:
        // `OnCreatureCreate`.
        match entry {
            NPC_HAKKAR => self.hakkar = Some(guid),
            NPC_LORKHAN => self.lorkhan = Some(guid),
            NPC_ZATH => self.zath = Some(guid),
            NPC_MANDOKIR => self.mandokir = Some(guid),
            NPC_PANTHER_TRIGGER => {
                if position.y < PANTHER_Y_SPLIT {
                    self.left_panthers.push(guid);
                } else {
                    self.right_panthers.push(guid);
                }
            }
            _ => {}
        }
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // A random panther trigger from the requested side. upstream: `SelectRandomPantherTrigger`.
        let list = match kind {
            PANTHER_LEFT => &self.left_panthers,
            PANTHER_RIGHT => &self.right_panthers,
            // Thekal reaching his adds. upstream: `GetSingleCreatureFromStorage(NPC_LORKHAN)` /
            // `(NPC_ZATH)`.
            NPC_LORKHAN => return self.lorkhan,
            NPC_ZATH => return self.zath,
            _ => return None,
        };
        list.choose(&mut rand::rng()).copied()
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // upstream: `AreaTrigger_at_zulgurub` — `if (pPlayer->IsGameMaster() || pPlayer->IsDead())
        // return false;`.
        if !player.living_non_gm() {
            return;
        }
        // Hakkar booms his warnings the first time a player crosses each trigger. upstream:
        // `DoYellAtTriggerIfCan` (one-shot, `DoOrSimulateScriptTextForThisInstance` on `NPC_HAKKAR`).
        match trigger {
            AREATRIGGER_ENTER if !self.intro_yelled => {
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: NPC_HAKKAR,
                    text_id: SAY_HAKKAR_PROTECT,
                });
                self.intro_yelled = true;
            }
            AREATRIGGER_ALTAR if !self.altar_yelled => {
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: NPC_HAKKAR,
                    text_id: SAY_MINION_DESTROY,
                });
                self.altar_yelled = true;
            }
            _ => {}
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
    }
}

// ── Thekal + the Zealot adds (the feign-death / resurrect trio) ───────────────────────────────--
// upstream: boss_thekal.cpp (`boss_thekal`, `mob_zealot_lorkhan`, `mob_zealot_zath`).
//
// All three carry death prevention: a killing blow clamps them to 1 HP and triggers the
// `just_prevented_death` feign — uninteractible, stand-state dead, Pacify Self, combat suspended,
// their instance slot raised to SPECIAL, and a 10-second resurrect timer armed. When a feigned
// member's timer fires it resurrects to full and rejoins the fight UNLESS all three are SPECIAL at
// once; then the adds stay down and Thekal — after a 5-second resurrection-visual beat — assumes
// his Tiger form (phase-2 spell list, death prevention dropped so he can finally be killed). So the
// raid must drop all three within the resurrect window. The upstream `ThekalResurrect` `SpellScript`
// (the dummy spell 24173 → `AI()->Revive()`) is inlined into each AI's resurrect timer here, since a
// `SpellScript` cannot reach the caster's `CreatureScript` across our split architecture.

// upstream: the `boss_thekal` `enum` (script_texts ids + spells + spell-list ids).
const SAY_THEKAL_AGGRO: i32 = -1_309_009;
const SAY_THEKAL_DEATH: i32 = -1_309_010;

/// The self-pacify cast applied while feigning death. upstream: `SPELL_PACIFY_SELF`.
const SPELL_PACIFY_SELF: u32 = 19_951;
/// Thekal's morph into Tiger form (the final phase). upstream: `SPELL_TIGER_FORM`.
const SPELL_THEKAL_TIGER_FORM: u32 = 24_169;
/// The resurrection beam visual cast before Tiger form. upstream: `SPELL_RESSURECTION_IMPACT_VISUAL`.
const SPELL_RESURRECTION_IMPACT_VISUAL: u32 = 24_171;
/// Thekal's Tiger-phase enrage below 11% health. upstream: `SPELL_ENRAGE` (8269).
const SPELL_THEKAL_ENRAGE: u32 = 8_269;

/// Thekal's troll-phase rotation. upstream: `SPELL_LIST_PHASE_1`.
const THEKAL_LIST_PHASE_1: u32 = 1_450_901;
/// Thekal's Tiger-phase rotation. upstream: `SPELL_LIST_PHASE_2`.
const THEKAL_LIST_PHASE_2: u32 = 1_450_902;

/// `UNIT_STAND_STATE_DEAD` (playing dead). upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
/// `UNIT_STAND_STATE_STAND`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_FLAG_UNINTERACTIBLE` (0x02000000 — untargetable while feigning / mid-resurrect). upstream:
/// Unit.h.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;

/// Thekal → Zealot: his resurrect found both adds feigned, so theirs is cancelled. upstream: the
/// `boss_thekalBaseAI::PreventRevive` call.
const EVENT_ZEALOT_PREVENT_REVIVE: u32 = 1;

/// The resurrect delay after feigning. upstream: `ResetTimer(ACTION_RESSURECTION, 10000)`.
const RESURRECT_DELAY_MS: u32 = 10_000;
/// The shortened delay when all three are already feigned. upstream: `ResetTimer(.., 1000)`.
const RESURRECT_FAST_MS: u32 = 1_000;
/// The resurrection-visual beat before Tiger form. upstream: `ResetTimer(THEKAL_RESS_PHASE_2_DELAY, 5000)`.
const TIGER_DELAY_MS: u32 = 5_000;
/// Thekal's Tiger-phase enrage threshold (11% health). upstream: `GetHealthPercent() < 11.0f`.
const THEKAL_ENRAGE_HEALTH_PCT: f32 = 0.11;

/// The phases of a feign-death member. upstream: `PHASE_NORMAL`/`PHASE_FAKE_DEATH`/`PHASE_WAITING`/
/// `PHASE_TIGER` (the adds only use the first two).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ThekalPhase {
    /// Fighting normally (death prevention on). upstream: `PHASE_NORMAL`.
    #[default]
    Normal,
    /// Feigning death, resurrect timer running. upstream: `PHASE_FAKE_DEATH`.
    FakeDeath,
    /// Resurrecting into the pre-Tiger visual (Thekal only). upstream: `PHASE_WAITING`.
    Waiting,
    /// Tiger form, the final killable phase (Thekal only). upstream: `PHASE_TIGER`.
    Tiger,
}

/// Stages the feign-death state shared by all three (the `JustPreventedDeath` body): untargetable,
/// stand-state dead, self-pacified, combat suspended. upstream: `boss_thekalBaseAI::JustPreventedDeath`.
fn enter_fake_death(ctx: &mut ScriptCtx<'_>) {
    ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
    ctx.set_stand_state(STAND_STATE_DEAD);
    ctx.cast_triggered_untargeted(SPELL_PACIFY_SELF);
    ctx.set_combat_movement(false);
    ctx.set_combat_script(true);
}

/// Clears the feign-death markers without healing (the `bOnlyFlags` revive). upstream:
/// `boss_thekalBaseAI::Revive(true)`.
fn revive_flags(ctx: &mut ScriptCtx<'_>) {
    ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    ctx.set_stand_state(STAND_STATE_STAND);
    ctx.remove_aura(SPELL_PACIFY_SELF);
}

/// A full revive back to normal combat: clear the feign markers, heal to full, reset threat, and
/// re-enable movement / melee / death prevention. upstream: `boss_thekalBaseAI::Revive(false)` with
/// the default `OnRevive` (no override) re-enabling combat.
fn revive_full(ctx: &mut ScriptCtx<'_>) {
    revive_flags(ctx);
    ctx.set_health_pct(1.0);
    ctx.reset_threat();
    ctx.set_combat_movement(true);
    ctx.set_death_prevention(true);
    ctx.set_combat_script(false);
    ctx.set_melee_enabled(true);
}

/// upstream: `boss_thekalAI`.
#[derive(Default)]
pub struct ThekalAi {
    /// The current phase.
    phase: ThekalPhase,
    /// The resurrect timer (armed when he feigns). upstream: `ACTION_RESSURECTION`.
    ress_ms: Option<u32>,
    /// The pre-Tiger resurrection-visual beat. upstream: `THEKAL_RESS_PHASE_2_DELAY`.
    tiger_delay_ms: Option<u32>,
    /// Whether the Tiger-phase enrage check is live. upstream: `THEKAL_TIGER_ENRAGE` action status.
    enrage_armed: bool,
    /// Whether the enrage has fired.
    enraged: bool,
}

impl ThekalAi {
    /// Whether both Zealot adds are feigned (so Thekal may go Tiger / the adds stay down).
    /// upstream: `boss_thekalAI::CanPreventAddsResurrect`.
    fn both_adds_feigned(ctx: &ScriptCtx<'_>) -> bool {
        ctx.map_get_data(TYPE_ZATH) == ENCOUNTER_SPECIAL
            && ctx.map_get_data(TYPE_LORKHAN) == ENCOUNTER_SPECIAL
    }

    /// The resurrect timer fired: if all three are feigned he begins the Tiger transition, otherwise
    /// he revives to keep fighting. upstream: the `ACTION_RESSURECTION` lambda + `OnRevive`.
    fn on_resurrect(&mut self, ctx: &mut ScriptCtx<'_>) {
        // With both adds feigned, stop their own resurrects before this slot leaves SPECIAL — a
        // Zealot timer still pending would otherwise read IN_PROGRESS and revive beside the Tiger.
        // upstream: `CanPreventAddsResurrect` → `PreventRevive` on Lor'Khan and Zath.
        if Self::both_adds_feigned(ctx) {
            for add in [NPC_LORKHAN, NPC_ZATH] {
                if let Some(guid) = ctx.map_select_guid(add) {
                    ctx.notify(guid, EVENT_ZEALOT_PREVENT_REVIVE);
                }
            }
        }
        ctx.map_set_data(TYPE_THEKAL, ENCOUNTER_IN_PROGRESS);
        if Self::both_adds_feigned(ctx) {
            // OnRevive's tiger path: stand up but stay untargetable for the resurrection visual.
            revive_flags(ctx);
            ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
            ctx.set_melee_enabled(false);
            let me = ctx.me();
            ctx.cast(me, SPELL_RESURRECTION_IMPACT_VISUAL);
            self.phase = ThekalPhase::Waiting;
            self.tiger_delay_ms = Some(TIGER_DELAY_MS);
        } else {
            revive_full(ctx);
            self.phase = ThekalPhase::Normal;
        }
    }

    /// The visual beat elapsed: assume Tiger form, the final killable phase. upstream: the
    /// `THEKAL_RESS_PHASE_2_DELAY` lambda.
    fn enter_tiger(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        ctx.cast(me, SPELL_THEKAL_TIGER_FORM);
        self.phase = ThekalPhase::Tiger;
        ctx.set_death_prevention(false);
        ctx.set_combat_script(false);
        ctx.set_melee_enabled(true);
        ctx.set_combat_movement(true);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.set_spell_list(THEKAL_LIST_PHASE_2);
        self.enrage_armed = true;
    }
}

impl CreatureScript for ThekalAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = ThekalAi::default();
        // Remove any feign-death markers (Revive only-flags) and arm the troll phase.
        revive_flags(ctx);
        ctx.set_death_prevention(true);
        ctx.set_combat_movement(true);
        ctx.set_combat_script(false);
        ctx.set_melee_enabled(true);
        ctx.set_spell_list(THEKAL_LIST_PHASE_1);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_THEKAL_AGGRO, None);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Only feign from the troll phase; later "prevented" hits (lingering DOTs) are ignored, and
        // Tiger phase has death prevention off entirely. upstream: the implicit `PHASE_NORMAL` guard.
        if self.phase != ThekalPhase::Normal {
            return;
        }
        enter_fake_death(ctx);
        self.phase = ThekalPhase::FakeDeath;
        ctx.map_set_data(TYPE_THEKAL, ENCOUNTER_SPECIAL);
        // If the two adds are already feigned, skip most of the wait. upstream: OnFakeingDeath.
        self.ress_ms = Some(if Self::both_adds_feigned(ctx) {
            RESURRECT_FAST_MS
        } else {
            RESURRECT_DELAY_MS
        });
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_THEKAL_DEATH, None);
        // The instance sheds Hakkar's Power stack and despawns the two Zealot adds.
        ctx.map_set_data(TYPE_THEKAL, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: JustReachedHome → SetData(TYPE_THEKAL, FAIL).
        ctx.map_set_data(TYPE_THEKAL, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The resurrect / tiger timers run even while feigned (combat is suspended, not update).
        if let Some(remaining) = self.ress_ms {
            if remaining <= diff {
                self.ress_ms = None;
                self.on_resurrect(ctx);
            } else {
                self.ress_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.tiger_delay_ms {
            if remaining <= diff {
                self.tiger_delay_ms = None;
                self.enter_tiger(ctx);
            } else {
                self.tiger_delay_ms = Some(remaining - diff);
            }
        }
        // Tiger-phase enrage below 11% health.
        if self.enrage_armed
            && !self.enraged
            && self.phase == ThekalPhase::Tiger
            && ctx.health_pct() < THEKAL_ENRAGE_HEALTH_PCT
        {
            let me = ctx.me();
            if ctx.cast(me, SPELL_THEKAL_ENRAGE) {
                self.enraged = true;
            }
        }
    }
}

/// upstream: `mob_zealot_lorkhanAI` / `mob_zealot_zathAI` (identical bar their instance slots — their
/// combat abilities come from their template spell lists). A Zealot resurrects on its timer only
/// while someone in the trio is still up; once all three are feigned it stays down for Thekal's Tiger
/// phase.
pub struct ZealotAi {
    /// The current phase (only `Normal` / `FakeDeath`).
    phase: ThekalPhase,
    /// The resurrect timer.
    ress_ms: Option<u32>,
    /// This Zealot's own encounter slot.
    my_slot: u32,
    /// The other Zealot's slot (checked, with Thekal's, to decide whether to resurrect).
    other_slot: u32,
}

impl ZealotAi {
    /// Zealot Lor'Khan. upstream: `mob_zealot_lorkhan`.
    #[must_use]
    pub fn lorkhan() -> Self {
        Self::new(TYPE_LORKHAN, TYPE_ZATH)
    }

    /// Zealot Zath. upstream: `mob_zealot_zath`.
    #[must_use]
    pub fn zath() -> Self {
        Self::new(TYPE_ZATH, TYPE_LORKHAN)
    }

    fn new(my_slot: u32, other_slot: u32) -> Self {
        ZealotAi {
            phase: ThekalPhase::Normal,
            ress_ms: None,
            my_slot,
            other_slot,
        }
    }
}

impl CreatureScript for ZealotAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = ThekalPhase::Normal;
        self.ress_ms = None;
        ctx.map_set_data(self.my_slot, ENCOUNTER_NOT_STARTED);
        revive_flags(ctx);
        ctx.set_death_prevention(true);
        ctx.set_combat_movement(true);
        ctx.set_combat_script(false);
        ctx.set_melee_enabled(true);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(self.my_slot, ENCOUNTER_IN_PROGRESS);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.phase != ThekalPhase::Normal {
            return;
        }
        enter_fake_death(ctx);
        self.phase = ThekalPhase::FakeDeath;
        ctx.map_set_data(self.my_slot, ENCOUNTER_SPECIAL);
        self.ress_ms = Some(RESURRECT_DELAY_MS);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Thekal rose for his Tiger phase while this Zealot lay feigned: stay down. upstream:
        // `boss_thekalBaseAI::PreventRevive` (`DisableTimer(ACTION_RESSURECTION)`).
        if event == EVENT_ZEALOT_PREVENT_REVIVE {
            self.ress_ms = None;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(remaining) = self.ress_ms else {
            return;
        };
        if remaining > diff {
            self.ress_ms = Some(remaining - diff);
            return;
        }
        self.ress_ms = None;
        // Resurrect only while Thekal or the other Zealot is still up; if all three are feigned,
        // stay down so Thekal can go Tiger. upstream: the `ACTION_RESSURECTION` guard.
        if ctx.map_get_data(TYPE_THEKAL) != ENCOUNTER_SPECIAL
            || ctx.map_get_data(self.other_slot) != ENCOUNTER_SPECIAL
        {
            revive_full(ctx);
            self.phase = ThekalPhase::Normal;
            ctx.map_set_data(self.my_slot, ENCOUNTER_IN_PROGRESS);
        }
    }
}

// ── Bloodlord Mandokir + Ohgan ────────────────────────────────────────────────────────────────--
// upstream: boss_mandokir.cpp (`boss_mandokir`, `mob_ohgan`, the Threatening Gaze aura).

// upstream: the `boss_mandokir` `enum` (npcs + script_texts ids + spells).
const NPC_OHGAN: u32 = 14_988;
const NPC_CHAINED_SPIRIT: u32 = 15_117;
const NPC_JINDO: u32 = 11_380;

const SAY_MANDOKIR_AGGRO: i32 = -1_309_015;
const SAY_DING_KILL: i32 = -1_309_016;
const SAY_GRATS_JINDO: i32 = -1_309_017;
const SAY_WATCH: i32 = -1_309_018;
const SAY_WATCH_WHISPER: i32 = -1_309_019;
const EMOTE_RAGE: i32 = -1_309_024;

/// His charge — its landing resets his threat. upstream: `SPELL_CHARGE`.
const SPELL_MANDOKIR_CHARGE: u32 = 24_408;
/// The gaze-triggered charge at a watched player who built threat. upstream: `SPELL_CHARGE_GAZE`.
const SPELL_CHARGE_GAZE: u32 = 24_315;
/// His enrage when Ohgan dies. upstream: `SPELL_ENRAGE` (23537).
const SPELL_MANDOKIR_ENRAGE: u32 = 23_537;
/// Yanks an out-of-line-of-sight watched player to him before the charge. upstream: `SPELL_SUMMON_PLAYER`.
const SPELL_SUMMON_PLAYER: u32 = 25_104;
/// His level-up buff every third kill. upstream: `SPELL_LEVEL_UP`.
const SPELL_LEVEL_UP: u32 = 24_312;
/// Summons his raptor Ohgan on aggro. upstream: `SPELL_SUMMON_BLOODLORDS_RAPTOR`.
const SPELL_SUMMON_BLOODLORDS_RAPTOR: u32 = 24_349;
/// Ohgan's Sunder Armor. upstream: `SPELL_SUNDERARMOR`.
const SPELL_SUNDER_ARMOR: u32 = 24_317;
/// A Chained Spirit's resurrect of a slain player. upstream: `SPELL_REVIVE`.
const SPELL_REVIVE: u32 = 24_341;

/// `UNIT_FLAG_IMMUNE_TO_PLAYER` (0x100 — dropped when Mandokir reaches the floor). upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

/// Kills between level-ups. upstream: `if (m_uiKillCount == 3)`.
const MANDOKIR_LEVELUP_KILLS: u8 = 3;
/// Range to find the Chained Spirit that resurrects a slain player. upstream: `GetClosestCreatureWithEntry(.., 50.0f)`.
const SPIRIT_REVIVE_RANGE: f32 = 50.0;

/// The `AI_EVENT_CUSTOM_A` notify (Threatening Gaze landed on a player). Local to the gaze↔Mandokir
/// channel. upstream: `AI_EVENT_CUSTOM_A`.
const MANDOKIR_EVENT_GAZE_APPLY: u32 = 1;
/// The `AI_EVENT_CUSTOM_B` notify (Threatening Gaze released). upstream: `AI_EVENT_CUSTOM_B`.
const MANDOKIR_EVENT_GAZE_REMOVE: u32 = 2;

/// Ohgan's first Sunder Armor delay. upstream: `AddCombatAction(0, 5000u)`.
const OHGAN_SUNDER_INITIAL_MS: u32 = 5_000;
/// Ohgan's Sunder Armor re-arm window. upstream: `ResetCombatAction(action, urand(10000, 15000))`.
const OHGAN_SUNDER_MIN_MS: u32 = 10_000;
const OHGAN_SUNDER_MAX_MS: u32 = 15_000;

/// Where the 19 Chained Spirits spawn around the arena. upstream: `aSpirits[]`.
const MANDOKIR_SPIRITS: [(f32, f32, f32, f32); 19] = [
    (-12_150.9, -1_956.24, 133.407, 2.578_35),
    (-12_157.1, -1_972.78, 133.947, 2.649_03),
    (-12_172.3, -1_982.63, 134.061, 1.486_64),
    (-12_194.0, -1_979.54, 132.194, 1.459_16),
    (-12_211.3, -1_978.49, 133.580, 1.357_05),
    (-12_228.4, -1_977.10, 132.728, 1.254_95),
    (-12_250.0, -1_964.78, 135.066, 0.929_01),
    (-12_264.0, -1_953.08, 134.072, 0.626_63),
    (-12_289.0, -1_924.00, 132.620, 5.378_29),
    (-12_267.3, -1_902.26, 131.328, 5.327_24),
    (-12_255.3, -1_893.53, 134.026, 5.064_13),
    (-12_229.9, -1_891.39, 134.704, 4.400_47),
    (-12_215.9, -1_889.09, 137.273, 4.702_85),
    (-12_200.5, -1_890.69, 135.777, 4.844_22),
    (-12_186.0, -1_890.12, 134.261, 4.365_13),
    (-12_246.3, -1_890.09, 135.475, 4.734_27),
    (-12_170.7, -1_894.85, 133.852, 3.516_90),
    (-12_279.0, -1_931.92, 136.130, 0.041_51),
    (-12_266.1, -1_940.72, 132.606, 0.709_10),
];

/// Has a slain player resurrected by the nearest Chained Spirit (Mandokir and Ohgan both do this).
/// upstream: `GetClosestCreatureWithEntry(victim, NPC_CHAINED_SPIRIT, 50.0f)->CastSpell(victim, SPELL_REVIVE)`.
fn chained_spirit_revive(ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
    if let Some(spirit) = ctx.nearest_creature_to(victim, NPC_CHAINED_SPIRIT, SPIRIT_REVIVE_RANGE) {
        ctx.creature_cast(spirit, victim, SPELL_REVIVE);
    }
}

/// upstream: `boss_mandokirAI`. His rotation (Charge / Whirlwind / Mortal Strike / Overpower /
/// Intimidating Shout / Threatening Gaze) is the data-driven spell list 1138201; the script owns the
/// spirits + raptor, the gaze watch/punish, the kill-streak level-up, and the descent gate.
#[derive(Default)]
pub struct MandokirAi {
    /// Players slain since the last level-up. upstream: `m_uiKillCount`.
    kill_count: u8,
    /// The threat on the watched player when the gaze landed (the punish threshold). upstream:
    /// `m_targetThreat`.
    target_threat: f32,
}

impl CreatureScript for MandokirAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.kill_count = 0;
        self.target_threat = 0.0;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_MANDOKIR_AGGRO, None);
        // Summon the ring of Chained Spirits (they resurrect his victims), unmount, and call Ohgan.
        for &(x, y, z, o) in &MANDOKIR_SPIRITS {
            ctx.summon_at(
                NPC_CHAINED_SPIRIT,
                (x, y, z, o),
                TempSpawn::corpse(),
                None,
                None,
            );
        }
        ctx.unmount();
        let me = ctx.me();
        ctx.cast(me, SPELL_SUMMON_BLOODLORDS_RAPTOR);
        ctx.map_set_data(TYPE_OHGAN, ENCOUNTER_IN_PROGRESS);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_OHGAN, ENCOUNTER_FAIL);
        // Despawn his summoned spirits (and raptor). upstream: cast DESPAWN_CHAINED_SPIRITS (a dummy
        // spell whose script ForcedDespawns each spirit) — collapsed to the engine-native despawn.
        ctx.despawn_summons();
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_OHGAN, ENCOUNTER_DONE);
        ctx.despawn_summons();
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, _target: ObjectGuid, spell: u32) {
        // His charge shuffles aggro. upstream: SpellHitTarget(SPELL_CHARGE) → DoResetThreat.
        if spell == SPELL_MANDOKIR_CHARGE {
            ctx.reset_threat();
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // Only a slain player counts — pets and totems his Whirlwind cuts down do not.
        // upstream: `KilledUnit`'s `if (victim->IsPlayer())`.
        if !victim.is_player() {
            return;
        }
        self.kill_count += 1;
        if self.kill_count == MANDOKIR_LEVELUP_KILLS {
            ctx.script_text(SAY_DING_KILL, None);
            ctx.script_text_by_entry(NPC_JINDO, SAY_GRATS_JINDO);
            ctx.cast_triggered_untargeted(SPELL_LEVEL_UP);
            self.kill_count = 0;
        }
        // The nearest Chained Spirit raises the slain player to fight on. upstream: KilledUnit.
        chained_spirit_revive(ctx, victim);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        match event {
            // Threatening Gaze landed on `sender`: watch them and remember their threat. upstream:
            // ReceiveAIEvent(AI_EVENT_CUSTOM_A).
            MANDOKIR_EVENT_GAZE_APPLY => {
                ctx.script_text(SAY_WATCH, Some(sender));
                ctx.script_text(SAY_WATCH_WHISPER, Some(sender));
                self.target_threat = ctx.threat_of(sender);
            }
            // Gaze released: if the watched player built threat past the mark, yank them into sight
            // (if needed) and charge. upstream: ReceiveAIEvent(AI_EVENT_CUSTOM_B).
            MANDOKIR_EVENT_GAZE_REMOVE
                if ctx.unit_health(sender) > 0 && ctx.threat_of(sender) > self.target_threat =>
            {
                if !ctx.within_los(sender) {
                    ctx.cast_triggered(sender, SPELL_SUMMON_PLAYER);
                }
                ctx.cast_triggered(sender, SPELL_CHARGE_GAZE);
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Ohgan joins the fight on Mandokir's current victim. upstream: JustSummoned(NPC_OHGAN).
        if entry == NPC_OHGAN
            && let Some(victim) = ctx.victim()
        {
            ctx.start_attack(summon, victim);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // Ohgan's death enrages Mandokir. upstream: SummonedCreatureJustDied(NPC_OHGAN).
        if entry == NPC_OHGAN {
            ctx.cast_triggered_untargeted(SPELL_MANDOKIR_ENRAGE);
            ctx.script_text(EMOTE_RAGE, None);
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Reached the floor: become attackable and pull the raid. upstream: MovementInform(POINT_DOWNSTAIRS).
        if move_type == world_core::scripts::POINT_MOTION_TYPE && point_id == POINT_DOWNSTAIRS {
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.set_in_combat_with_zone();
        }
    }
}

/// upstream: `mob_ohganAI` (Mandokir's raptor — Sunder Armor on a timer; his death enrages Mandokir
/// via the summon-died hook above).
#[derive(Default)]
pub struct OhganAi {
    /// Time until the next Sunder Armor.
    sunder_ms: u32,
}

impl CreatureScript for OhganAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.sunder_ms = OHGAN_SUNDER_INITIAL_MS;
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // upstream: `mob_ohganAI::KilledUnit`'s `if (victim->IsPlayer())`.
        if victim.is_player() {
            chained_spirit_revive(ctx, victim);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.sunder_ms <= diff {
            if ctx.cast(victim, SPELL_SUNDER_ARMOR) {
                self.sunder_ms = urand(OHGAN_SUNDER_MIN_MS, OHGAN_SUNDER_MAX_MS);
            }
        } else {
            self.sunder_ms -= diff;
        }
    }
}

/// Threatening Gaze (24314) — as it lands on / leaves a player it pings Mandokir (the caster) so he
/// watches the target and punishes a threat gain. upstream: `ThreateningGaze::OnApply`.
pub struct ThreateningGaze;

impl AuraScript for ThreateningGaze {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, _eff_index: usize) {
        ctx.notify(caster, MANDOKIR_EVENT_GAZE_APPLY);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        ctx.notify(caster, MANDOKIR_EVENT_GAZE_REMOVE);
    }
}

// ── High Priestess Arlokk + the Zulian Prowlers ─────────────────────────────────────────────────
// upstream: boss_arlokk.cpp (`boss_arlokk`, `npc_zulian_prowler`).

// upstream: the `boss_arlokk` `enum` (script_texts ids + spells + spell-list ids).
const SAY_ARLOKK_AGGRO: i32 = -1_309_011;
const SAY_FEAST_PANTHER: i32 = -1_309_012;
const SAY_ARLOKK_DEATH: i32 = -1_309_013;

/// Marks a player as the panthers' feast target (drives her taunt line). upstream: `SPELL_MARK_ARLOKK`.
const SPELL_MARK_ARLOKK: u32 = 24_210;
/// Her panther-form morph (phase 2). upstream: `SPELL_PANTHER_TRANSFORM`.
const SPELL_PANTHER_TRANSFORM: u32 = 24_190;
/// The periodic prowler-summon aura she plants on a panther trigger. upstream: `SPELL_SUMMON_ZULIAN_PROWLERS`.
const SPELL_SUMMON_ZULIAN_PROWLERS: u32 = 24_247;
/// Wipes her threat as she enters panther form. upstream: `SPELL_HATE_TO_ZERO`.
const SPELL_HATE_TO_ZERO: u32 = 20_538;
/// Her vanish — its list cast drives the stealth/reappear sequence. upstream: `SPELL_VANISH`.
const SPELL_ARLOKK_VANISH: u32 = 24_223;
/// The teleport that hides her on vanish. upstream: `SPELL_VANISH_TELEPORT`.
const SPELL_VANISH_TELEPORT: u32 = 24_228;
/// The deep-invisibility she holds while vanished. upstream: `SPELL_SUPER_INVIS`.
const SPELL_SUPER_INVIS: u32 = 24_235;
/// The morph-back visual leaving panther form. upstream: `SPELL_TRANSFORM_VISUAL` (24085).
const SPELL_ARLOKK_TRANSFORM_VISUAL: u32 = 24_085;
/// Zulian Prowlers sneak on spawn. upstream: `SPELL_SNEAK`.
const SPELL_PROWLER_SNEAK: u32 = 22_766;

/// Her troll-form rotation. upstream: `SPELL_LIST_PHASE_1`.
const ARLOKK_LIST_PHASE_1: u32 = 1_451_501;
/// Her panther-form rotation. upstream: `SPELL_LIST_PHASE_2`.
const ARLOKK_LIST_PHASE_2: u32 = 1_451_502;

/// Where summoned prowlers converge to aid Arlokk. upstream: `aArlokkWallShieldPos`.
const ARLOKK_WALL_SHIELD: (f32, f32, f32) = (-11_494.76, -1_627.56, 41.30);

/// The troll/panther toggle in troll form. upstream: `AddCombatAction(ARLOKK_PHASE_TRANSITION, 30000u)`.
const ARLOKK_PHASE_TROLL_MS: u32 = 30_000;
/// How long she holds panther form. upstream: `ResetCombatAction(action, 120000)`.
const ARLOKK_PHASE_PANTHER_MS: u32 = 120_000;
/// Delay after vanishing before she picks a fresh victim. upstream: `ResetTimer(ARLOKK_INVIS_SELECT, 10000)`.
const ARLOKK_INVIS_SELECT_MS: u32 = 10_000;
/// How long the vanish lasts. upstream: `ResetTimer(ARLOKK_INVIS_TIMER, 50000)`.
const ARLOKK_INVIS_TIMER_MS: u32 = 50_000;

/// upstream: `boss_arlokkAI`. She is summoned by the gong; her rotation (Shadow Word: Pain, Mark,
/// Ravage, Whirlwind, Vanish) is the data-driven spell list, and the script owns the troll/panther
/// phase toggle, the vanish sequence, the prowler summons, and her feast line.
#[derive(Default)]
pub struct ArlokkAi {
    /// Time to the next troll/panther toggle.
    phase_ms: u32,
    /// Whether she is currently the panther (phase 2). upstream: `m_bIsPhaseTwo`.
    panther_form: bool,
    /// Post-vanish "pick a victim" timer. upstream: `ARLOKK_INVIS_SELECT`.
    invis_select_ms: Option<u32>,
    /// Vanish-duration timer. upstream: `ARLOKK_INVIS_TIMER`.
    invis_timer_ms: Option<u32>,
    /// The left panther trigger she planted prowlers on (stopped on evade/death). upstream: `m_pTrigger1`.
    trigger_left: Option<ObjectGuid>,
    /// The right panther trigger. upstream: `m_pTrigger2`.
    trigger_right: Option<ObjectGuid>,
}

impl ArlokkAi {
    /// Stops both panther triggers summoning prowlers. upstream: `DoStopZulianProwlers`.
    fn stop_prowlers(&self, ctx: &mut ScriptCtx<'_>) {
        for trigger in [self.trigger_left, self.trigger_right]
            .into_iter()
            .flatten()
        {
            ctx.creature_remove_aura(trigger, SPELL_SUMMON_ZULIAN_PROWLERS);
        }
    }
}

impl CreatureScript for ArlokkAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase_ms = ARLOKK_PHASE_TROLL_MS;
        self.panther_form = false;
        self.invis_select_ms = None;
        self.invis_timer_ms = None;
        self.trigger_left = None;
        self.trigger_right = None;
        ctx.set_combat_script(false);
        ctx.set_combat_movement(true);
        ctx.set_melee_enabled(true);
        ctx.set_spell_list(ARLOKK_LIST_PHASE_1);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_ARLOKK_AGGRO, None);
        // Plant the prowler-summon aura on one panther trigger per side. upstream: Aggro.
        self.trigger_left = ctx.map_select_guid(PANTHER_LEFT);
        if let Some(trigger) = self.trigger_left {
            ctx.creature_cast(trigger, trigger, SPELL_SUMMON_ZULIAN_PROWLERS);
        }
        self.trigger_right = ctx.map_select_guid(PANTHER_RIGHT);
        if let Some(trigger) = self.trigger_right {
            ctx.creature_cast(trigger, trigger, SPELL_SUMMON_ZULIAN_PROWLERS);
        }
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, target: ObjectGuid) {
        match spell {
            // She taunts the player her panthers will feast on. upstream: OnSpellCast(MARK_ARLOKK).
            SPELL_MARK_ARLOKK => ctx.script_text(SAY_FEAST_PANTHER, Some(target)),
            // Vanish: hide, drop threat, suspend combat, and arm the reappear timers. upstream:
            // the ArlokkVanish SpellScript's casts + the CUSTOM_A handler, inlined.
            SPELL_ARLOKK_VANISH => {
                ctx.cast_triggered_untargeted(SPELL_VANISH_TELEPORT);
                ctx.cast_triggered_untargeted(SPELL_SUPER_INVIS);
                ctx.reset_threat();
                ctx.set_combat_script(true);
                ctx.set_melee_enabled(false);
                self.invis_select_ms = Some(ARLOKK_INVIS_SELECT_MS);
                self.invis_timer_ms = Some(ARLOKK_INVIS_TIMER_MS);
            }
            _ => {}
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_ARLOKK, ENCOUNTER_FAIL);
        self.stop_prowlers(ctx);
        ctx.set_spell_list(ARLOKK_LIST_PHASE_1);
        // She is a summon — despawn on a wipe. upstream: JustReachedHome → ForcedDespawn.
        ctx.despawn();
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_ARLOKK_DEATH, None);
        // Restore visibility in case she was killed by DOTs while vanished. upstream: JustDied.
        ctx.set_invisible(false);
        self.stop_prowlers(ctx);
        ctx.map_set_data(TYPE_ARLOKK, ENCOUNTER_DONE);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The vanish timers run even while combat is suspended.
        if let Some(remaining) = self.invis_select_ms {
            if remaining <= diff {
                self.invis_select_ms = None;
                if let Some(target) = ctx.random_player_attacker() {
                    let me = ctx.me();
                    ctx.start_attack(me, target);
                }
                ctx.set_combat_movement(false);
            } else {
                self.invis_select_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.invis_timer_ms {
            if remaining <= diff {
                self.invis_timer_ms = None;
                ctx.remove_aura(SPELL_SUPER_INVIS);
                ctx.set_combat_script(false);
                ctx.set_combat_movement(true);
                ctx.set_melee_enabled(true);
            } else {
                self.invis_timer_ms = Some(remaining - diff);
            }
        }
        if ctx.victim().is_none() {
            return;
        }
        // The troll/panther phase toggle.
        if self.phase_ms <= diff {
            let me = ctx.me();
            if self.panther_form {
                if ctx.cast(me, SPELL_ARLOKK_TRANSFORM_VISUAL) {
                    ctx.remove_aura(SPELL_PANTHER_TRANSFORM);
                    ctx.set_spell_list(ARLOKK_LIST_PHASE_1);
                    self.panther_form = false;
                    self.phase_ms = ARLOKK_PHASE_TROLL_MS;
                }
            } else if ctx.cast(me, SPELL_PANTHER_TRANSFORM) {
                ctx.cast(me, SPELL_HATE_TO_ZERO);
                ctx.set_spell_list(ARLOKK_LIST_PHASE_2);
                self.panther_form = true;
                self.phase_ms = ARLOKK_PHASE_PANTHER_MS;
            }
        } else {
            self.phase_ms -= diff;
        }
    }
}

/// upstream: `npc_zulian_prowlerAI`. Summoned by Arlokk's panther triggers — sneaks and runs to her
/// wall shield to join the fight.
#[derive(Default)]
pub struct ZulianProwlerAi {
    /// Whether it has already moved to aid (done once on spawn). upstream: `m_bMoveToAid`.
    moved: bool,
}

impl CreatureScript for ZulianProwlerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.moved {
            return;
        }
        let me = ctx.me();
        ctx.cast(me, SPELL_PROWLER_SNEAK);
        let (x, y, z) = ARLOKK_WALL_SHIELD;
        ctx.move_to(x, y, z);
        self.moved = true;
    }
}

/// The Gong of Bethekk — ringing it starts Arlokk's encounter: the instance seals the forcefield
/// (and the gong goober's own event dbscript summons Arlokk). Re-ringing while she is up or already
/// defeated does nothing. upstream: `GOUse_go_gong_of_bethekk`.
pub struct GongOfBethekk;

impl GoUseScript for GongOfBethekk {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let state = ctx.map_get_data(TYPE_ARLOKK);
        if state == ENCOUNTER_DONE || state == ENCOUNTER_IN_PROGRESS {
            return true; // consumed: she is already engaged or dead — do not re-summon.
        }
        ctx.map_set_data(TYPE_ARLOKK, ENCOUNTER_IN_PROGRESS);
        false // run the default goober behaviour so its event summons Arlokk.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;

    fn hakkar_guid() -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_HAKKAR, 1)
    }

    /// A position at the given Y (the only coordinate the panther split cares about).
    fn at_y(y: f32) -> Position {
        Position {
            map: 309,
            zone: 0,
            x: 0.0,
            y,
            z: 0.0,
            orientation: 0.0,
        }
    }

    #[test]
    fn priest_death_queues_one_power_down_cast() {
        // Arrange
        let mut zg = InstanceZulgurub::default();
        zg.on_creature_create(NPC_HAKKAR, hakkar_guid(), at_y(0.0));

        // Act
        zg.set_data(TYPE_MARLI, ENCOUNTER_DONE);

        // Assert
        assert_eq!(
            zg.take_effects(),
            vec![MapEffect::CreatureCastSpell {
                caster: hakkar_guid(),
                target: hakkar_guid(),
                spell: SPELL_HAKKAR_POWER_DOWN,
            }],
            "a High Priest's death should shed one of Hakkar's Power stacks"
        );
        assert_eq!(zg.get_data(TYPE_MARLI), ENCOUNTER_DONE);
    }

    #[test]
    fn power_down_is_skipped_until_hakkar_is_known() {
        // Arrange — Hakkar never spawned (no guid captured).
        let mut zg = InstanceZulgurub::default();

        // Act
        zg.set_data(TYPE_JEKLIK, ENCOUNTER_DONE);

        // Assert
        assert!(
            zg.take_effects().is_empty(),
            "with no stored Hakkar there is nobody to cast Power Down"
        );
    }

    #[test]
    fn non_priest_slots_store_without_a_power_down() {
        // Arrange
        let mut zg = InstanceZulgurub::default();
        zg.on_creature_create(NPC_HAKKAR, hakkar_guid(), at_y(0.0));

        // Act — a non-priest slot (Lorkhan) reaching DONE must not touch Hakkar's stacks.
        zg.set_data(TYPE_LORKHAN, ENCOUNTER_DONE);

        // Assert
        assert!(zg.take_effects().is_empty());
        assert_eq!(zg.get_data(TYPE_LORKHAN), ENCOUNTER_DONE);
    }

    #[test]
    fn thekal_death_sheds_a_stack_and_despawns_both_adds() {
        // Arrange
        let lorkhan = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_LORKHAN, 2);
        let zath = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_ZATH, 3);
        let mut zg = InstanceZulgurub::default();
        zg.on_creature_create(NPC_HAKKAR, hakkar_guid(), at_y(0.0));
        zg.on_creature_create(NPC_LORKHAN, lorkhan, at_y(0.0));
        zg.on_creature_create(NPC_ZATH, zath, at_y(0.0));

        // Act
        zg.set_data(TYPE_THEKAL, ENCOUNTER_DONE);

        // Assert
        assert_eq!(
            zg.take_effects(),
            vec![
                MapEffect::CreatureCastSpell {
                    caster: hakkar_guid(),
                    target: hakkar_guid(),
                    spell: SPELL_HAKKAR_POWER_DOWN,
                },
                MapEffect::ForcedDespawnCreature(lorkhan),
                MapEffect::ForcedDespawnCreature(zath),
            ],
            "Thekal's death sheds a Power stack and clears both Zealot adds"
        );
    }

    #[test]
    fn arlokk_engaged_seals_the_forcefield_then_death_opens_it() {
        // Arrange
        let mut zg = InstanceZulgurub::default();
        zg.on_creature_create(NPC_HAKKAR, hakkar_guid(), at_y(0.0));

        // Act / Assert — ringing the gong (IN_PROGRESS) closes the forcefield.
        zg.set_data(TYPE_ARLOKK, ENCOUNTER_IN_PROGRESS);
        assert_eq!(
            zg.take_effects(),
            vec![MapEffect::SetDoorOpen {
                entry: GO_FORCEFIELD,
                open: false,
            }],
            "engaging Arlokk seals her chamber"
        );

        // Act / Assert — her death opens it and sheds a Power stack.
        zg.set_data(TYPE_ARLOKK, ENCOUNTER_DONE);
        assert_eq!(
            zg.take_effects(),
            vec![
                MapEffect::SetDoorOpen {
                    entry: GO_FORCEFIELD,
                    open: true,
                },
                MapEffect::CreatureCastSpell {
                    caster: hakkar_guid(),
                    target: hakkar_guid(),
                    spell: SPELL_HAKKAR_POWER_DOWN,
                },
            ],
            "Arlokk's death opens the forcefield and sheds a Power stack"
        );
    }

    #[test]
    fn ohgan_special_sends_mandokir_downstairs() {
        // Arrange
        let mandokir = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_MANDOKIR, 4);
        let mut zg = InstanceZulgurub::default();
        zg.on_creature_create(NPC_MANDOKIR, mandokir, at_y(0.0));

        // Act — a Vilebranch Speaker's death sets OHGAN to SPECIAL.
        zg.set_data(TYPE_OHGAN, ENCOUNTER_SPECIAL);

        // Assert
        let (x, y, z) = MANDOKIR_DOWNSTAIRS;
        assert_eq!(
            zg.take_effects(),
            vec![
                MapEffect::SetCreatureWalk {
                    guid: mandokir,
                    walk: false,
                },
                MapEffect::CreatureMoveToPoint {
                    guid: mandokir,
                    x,
                    y,
                    z,
                    point_id: POINT_DOWNSTAIRS,
                }
            ],
            "OHGAN SPECIAL runs Mandokir off his perch"
        );
    }

    #[test]
    fn panther_triggers_split_left_and_right_by_position() {
        // Arrange
        let left = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_PANTHER_TRIGGER, 10);
        let right = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_PANTHER_TRIGGER, 11);
        let mut zg = InstanceZulgurub::default();

        // Act — south of the split goes left, the rest right.
        zg.on_creature_create(NPC_PANTHER_TRIGGER, left, at_y(-1700.0));
        zg.on_creature_create(NPC_PANTHER_TRIGGER, right, at_y(-1600.0));

        // Assert (one per side, so the random pick is deterministic).
        assert_eq!(zg.select_guid(PANTHER_LEFT), Some(left));
        assert_eq!(zg.select_guid(PANTHER_RIGHT), Some(right));
    }

    /// Hakkar's warning answers only a living, non-GM player: a GM or a corpse crossing the
    /// entrance leaves the one-shot yell for the next real crosser.
    /// upstream: `zulgurub.cpp` `AreaTrigger_at_zulgurub` (`if (pPlayer->IsGameMaster() ||
    /// pPlayer->IsDead()) return false;`)
    #[test]
    fn hakkar_ignores_a_gm_or_a_dead_crosser() {
        let mut zg = InstanceZulgurub::default();
        for crosser in [
            world_core::scripts::AreaTriggerPlayer {
                alive: true,
                game_master: true,
            },
            world_core::scripts::AreaTriggerPlayer {
                alive: false,
                game_master: false,
            },
        ] {
            zg.on_area_trigger(AREATRIGGER_ENTER, crosser);
            assert!(zg.take_effects().is_empty(), "{crosser:?} draws no yell");
        }
        zg.on_area_trigger(
            AREATRIGGER_ENTER,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(zg.take_effects().len(), 1, "the yell is still unspent");
    }

    #[test]
    fn hakkar_yells_once_at_the_entrance_trigger() {
        // Arrange
        let mut zg = InstanceZulgurub::default();

        // Act / Assert — the first crossing makes Hakkar yell.
        zg.on_area_trigger(
            AREATRIGGER_ENTER,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(
            zg.take_effects(),
            vec![MapEffect::MonsterScriptText {
                entry: NPC_HAKKAR,
                text_id: SAY_HAKKAR_PROTECT,
            }],
            "entering Zul'Gurub triggers Hakkar's warning"
        );

        // Act / Assert — re-crossing is silent (one-shot).
        zg.on_area_trigger(
            AREATRIGGER_ENTER,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(
            zg.take_effects().is_empty(),
            "the entrance yell is one-shot"
        );
    }

    #[test]
    fn delusions_of_jindo_shade_pipeline_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — the curse's summon trigger and the Shade's own opener AI both resolve;
        // without either the signature Jin'do mechanic is dead code (spell 24306 is aura-only and
        // 14986 carries no ScriptName).
        assert!(
            registry.spell_script(24_306).is_some(),
            "Delusions of Jin'do (24306) must trigger the Shade summon (24308)"
        );
        assert!(
            registry.create_for_entry(14_986).is_some(),
            "the Shade of Jin'do (14986) must carry its opener AI"
        );
    }

    /// The curse summons its Shade from `OnHit` — once it has reached the raider, hit or resisted —
    /// not as the cast goes off. upstream: `zulgurubScripts.cpp` `DelusionsOfJindo::OnHit`
    /// (:161-165, `missInfo` unused).
    #[tokio::test]
    async fn delusions_of_jindo_summons_its_shade_on_hit_or_miss() {
        use world_core::scripts::SpellScript;
        use world_core::spells::{SpellMiss, SpellTemplate};
        use world_core::world::testkit::ScriptHarness;
        // A caster marker standing in for the Shade summon.
        let mut summon = SpellTemplate::test_zeroed();
        summon.id = super::SPELL_SUMMON_SHADE_OF_JINDO;
        summon.effect = [6, 0, 0];
        summon.implicit_target_a = [1, 0, 0];
        summon.apply_aura = [4, 0, 0];
        let fresh = || {
            let mut map = ScriptHarness::new().with_spells([summon.clone()]);
            let jindo = map.spawn_creature(11_380, |_| {});
            let raider = map.spawn_player();
            (map, jindo, raider)
        };
        let summoned = |map: &mut ScriptHarness, jindo| {
            map.aura_casters(jindo, super::SPELL_SUMMON_SHADE_OF_JINDO)
                .len()
        };

        let (mut map, jindo, _) = fresh();
        DelusionsOfJindo.on_cast(&mut map.ctx(jindo), jindo);
        assert_eq!(summoned(&mut map, jindo), 0, "not as the cast goes off");

        let (mut map, jindo, raider) = fresh();
        DelusionsOfJindo.on_hit(&mut map.ctx(raider), jindo);
        assert_eq!(summoned(&mut map, jindo), 1, "a landed curse");

        let (mut map, jindo, raider) = fresh();
        DelusionsOfJindo.on_miss(&mut map.ctx(raider), jindo, SpellMiss::RESIST);
        assert_eq!(summoned(&mut map, jindo), 1, "a resisted curse");
    }

    #[test]
    fn hazzarah_illusion_fanout_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — 24728's script effect fans out the other two illusion summons; unbound,
        // each Sleep phase raises one Nightmare Illusion instead of three.
        assert!(
            registry.spell_script(24_728).is_some(),
            "Summon Nightmare Illusions (24728) must fan out 24681 + 24729"
        );
    }

    #[test]
    fn wyvern_sting_expiry_hands_over_the_dot() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — the ZG trash Wyvern Sting needs its expiry aura script (Huhuran's 26180
        // twin is bound separately) or the sleep ends with no 24336 damage DoT.
        assert!(
            registry.aura_script(24_335).is_some(),
            "Wyvern Sting (24335) must cast the 24336 DoT when the sleep expires"
        );
    }

    #[test]
    fn marli_wipe_respawns_the_spider_eggs() {
        // Arrange
        let mut zg = InstanceZulgurub::default();

        // Act — a Mar'li wipe (her on_evade reports FAIL).
        zg.set_data(TYPE_MARLI, ENCOUNTER_FAIL);

        // Assert
        assert_eq!(
            zg.take_effects(),
            vec![MapEffect::RespawnGameObject {
                entry: GO_SPIDER_EGG,
                despawn_secs: REARM_SECS,
            }],
            "a Mar'li wipe re-arms the spider eggs"
        );
    }

    /// When Thekal's resurrect fires with both Zealots feigned, it stops their own resurrects:
    /// the adds stay down through his Tiger phase. A Zealot's pending timer used to see Thekal's
    /// slot back at `IN_PROGRESS` and revive it at full health beside the Tiger.
    /// upstream: `boss_thekal.cpp` `ACTION_RESSURECTION` → `CanPreventAddsResurrect` →
    /// `PreventRevive` (`DisableTimer(ACTION_RESSURECTION)`) on Lor'Khan and Zath.
    #[tokio::test]
    async fn the_zealots_stay_down_once_thekal_rises_for_his_tiger_phase() {
        // Arrange — the trio, known to the instance.
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(309, 1)
            .with_map_script(Box::<InstanceZulgurub>::default());
        let zath = map.spawn_scripted(NPC_ZATH, Box::new(ZealotAi::zath()), |_| {});
        let lorkhan = map.spawn_scripted(NPC_LORKHAN, Box::new(ZealotAi::lorkhan()), |_| {});
        let thekal = map.spawn_scripted(14_509, Box::<ThekalAi>::default(), |_| {});
        for unit in [zath, lorkhan, thekal] {
            map.announce_creature(unit);
        }

        // Act — Zath, then Lor'Khan, then Thekal feign; Thekal's fast resurrect fires first.
        for unit in [zath, lorkhan, thekal] {
            map.dispatch(unit, |script, ctx| script.just_prevented_death(ctx));
        }
        map.update(thekal, RESURRECT_FAST_MS);
        map.update(zath, RESURRECT_DELAY_MS);
        map.update(lorkhan, RESURRECT_DELAY_MS);

        // Assert — both Zealots are still lying feigned.
        for (name, unit) in [("Zath", zath), ("Lor'Khan", lorkhan)] {
            let flags = map.creature(unit).map_or(0, |c| c.unit_flags);
            assert_ne!(
                flags & UNIT_FLAG_UNINTERACTIBLE,
                0,
                "{name} stays down for the Tiger phase"
            );
        }
    }

    /// Mandokir only counts players: his level-up every third kill, and the Chained Spirit's
    /// revive, ignore the pets and totems his Whirlwind cuts down.
    /// upstream: `boss_mandokir.cpp` `KilledUnit` (`if (victim->IsPlayer())`).
    #[tokio::test]
    async fn mandokir_levels_up_on_player_kills_only() {
        // Arrange — 24312 as a self-applied marker aura, so the level-up shows on him.
        let mut level_up = world_core::spells::SpellTemplate::test_zeroed();
        level_up.id = SPELL_LEVEL_UP;
        level_up.effect = [6, 0, 0];
        level_up.implicit_target_a = [1, 0, 0];
        level_up.apply_aura = [22, 0, 0];
        level_up.misc_value = [1, 0, 0];
        level_up.base_dice = [1, 0, 0];
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(309, 1)
            .with_spells([level_up]);
        let mandokir = map.spawn_scripted(11_382, Box::<MandokirAi>::default(), |_| {});
        let totem = map.spawn_creature(5_925, |_| {});

        // Act — three totems fall to him.
        for _ in 0..MANDOKIR_LEVELUP_KILLS {
            map.dispatch(mandokir, |script, ctx| script.killed_unit(ctx, totem));
        }

        // Assert
        assert!(
            map.aura_casters(mandokir, SPELL_LEVEL_UP).is_empty(),
            "creature kills never level him"
        );

        // Act / Assert — three players do.
        let player = map.spawn_player();
        for _ in 0..MANDOKIR_LEVELUP_KILLS {
            map.dispatch(mandokir, |script, ctx| script.killed_unit(ctx, player));
        }
        assert_eq!(map.aura_casters(mandokir, SPELL_LEVEL_UP), vec![mandokir]);
    }

    /// Jeklik's first Bat Rider hovers where it lands for 15 s, then drops its Liquid Fire and banks
    /// into the bombing path; only the second sets off at once. upstream: `boss_jeklik.cpp`
    /// `JEKLIK_PHASE_BATS` (first rider `MoveIdle()` + `ResetTimer(JEKLIK_DELAYED_BAT, 15000)`,
    /// second rider `CastSpell(SPELL_LIQUID_FIRE)` + `MovePath(1)`) and the `JEKLIK_DELAYED_BAT`
    /// action (`CastSpell(SPELL_LIQUID_FIRE)` + `MovePath(1)` on the first).
    #[tokio::test]
    async fn jekliks_first_bat_rider_idles_before_its_bombing_run() {
        use world_core::motion::motion_master::GeneratorKind;
        // Arrange — Jeklik in troll form, fighting, about to cross 35%.
        let mut fire = world_core::spells::SpellTemplate::test_zeroed();
        fire.id = SPELL_LIQUID_FIRE;
        fire.effect = [6, 0, 0];
        fire.implicit_target_a = [1, 0, 0];
        fire.apply_aura = [22, 0, 0];
        fire.misc_value = [1, 0, 0];
        fire.base_dice = [1, 0, 0];
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(309, 1)
            .with_spells([fire]);
        map.add_movement_path(
            NPC_BAT_RIDER,
            JEKLIK_BAT_RIDER_PATH_ID,
            &[
                (1, -12_298.0, -1_368.5, 145.4),
                (2, -12_280.0, -1_380.0, 140.0),
                (3, -12_260.0, -1_390.0, 140.0),
            ],
        );
        let player = map.spawn_player();
        let jeklik = map.spawn_scripted(
            14_517,
            Box::new(JeklikAi {
                troll_form: true,
                ..JeklikAi::default()
            }),
            |creature| {
                creature.faction = 14;
                creature.level = 63;
            },
        );
        map.engage(jeklik, player);
        if let Some(creature) = map.creature_mut(jeklik) {
            creature.health = creature.max_health / 10;
        }

        // Act — the bat-rider phase fires; the first rider lands.
        map.update(jeklik, 100);
        let riders: Vec<ObjectGuid> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| summon.entry == NPC_BAT_RIDER)
            .map(|summon| summon.guid)
            .collect();
        assert_eq!(riders.len(), 2, "two Bat Riders");
        let (Some(&first), Some(&second)) = (riders.first(), riders.get(1)) else {
            panic!("two Bat Riders");
        };
        map.land_summon(first, jeklik);

        // Assert — only the second rider is bound for the path; the first hovers silent.
        assert_eq!(map.summon_path(second), Some(JEKLIK_BAT_RIDER_PATH_ID));
        assert_eq!(map.summon_path(first), None, "the first rider idles");
        map.update(jeklik, JEKLIK_DELAYED_BAT_MS - 600);
        assert_ne!(map.motion_kind(first), Some(GeneratorKind::Waypoint));
        assert!(map.aura_casters(first, SPELL_LIQUID_FIRE).is_empty());

        // Act — the 15 s elapse.
        map.update(jeklik, 600);

        // Assert — fire, and off on the bombing run.
        assert_eq!(map.aura_casters(first, SPELL_LIQUID_FIRE), vec![first]);
        assert_eq!(map.motion_kind(first), Some(GeneratorKind::Waypoint));
    }
}

#[cfg(test)]
mod jeklik_levitate_tests {
    use world_core::entities::Position;
    use world_core::world::testkit::ScriptHarness;

    use super::{JeklikAi, NPC_BAT_RIDER, NPC_FRENZIED_BAT};

    /// High Priestess Jeklik.
    const NPC_JEKLIK: u32 = 14_517;

    /// Both kinds of Jeklik's summons levitate as well as hover. upstream: `boss_jeklik.cpp`
    /// `JustSummoned` — `summoned->SetLevitate(true)` + `SetHover(true)`.
    #[tokio::test]
    async fn jekliks_summons_levitate() {
        // Arrange
        let mut map = ScriptHarness::new();
        let jeklik = map.spawn_scripted(NPC_JEKLIK, Box::<JeklikAi>::default(), |_| {});
        let bat = map.spawn_creature(NPC_FRENZIED_BAT, |_| {});
        let rider = map.spawn_creature(NPC_BAT_RIDER, |_| {});

        // Act
        map.dispatch(jeklik, |script, ctx| {
            script.on_summoned(ctx, bat, NPC_FRENZIED_BAT);
            script.on_summoned(ctx, rider, NPC_BAT_RIDER);
        });

        // Assert
        for summon in [bat, rider] {
            let creature = map.creature(summon).expect("the summon stands");
            assert!(creature.levitating && creature.hover);
        }
    }

    /// Jeklik ignores the pathfinder home: as she evades she blinks straight back to her spawn
    /// point and facing, then evades as usual. upstream: `boss_jeklik.cpp` `EnterEvadeMode` —
    /// `GetRespawnCoord` + `NearTeleportTo` before `ScriptedAI::EnterEvadeMode()`.
    #[tokio::test]
    async fn jeklik_blinks_to_her_spawn_point_as_she_evades() {
        // Arrange — Jeklik spawned at the altar, fighting up on the ledge.
        let mut map = ScriptHarness::new();
        let jeklik = map.spawn_scripted(NPC_JEKLIK, Box::<JeklikAi>::default(), |c| {
            c.position.x = -12_270.0;
            c.position.y = -1_410.0;
            c.position.z = 132.0;
        });
        let spawn = Position {
            map: 0,
            zone: 0,
            x: -12_291.9,
            y: -1_380.1,
            z: 144.9,
            orientation: 2.3,
        };
        map.set_spawn_origin(jeklik, spawn);
        let player = map.spawn_player();
        map.engage(jeklik, player);

        // Act
        map.evade(jeklik);

        // Assert
        let at = map.creature(jeklik).expect("Jeklik stands").position;
        assert_eq!(
            (at.x, at.y, at.z, at.orientation),
            (spawn.x, spawn.y, spawn.z, spawn.orientation)
        );
    }
}

#[cfg(test)]
mod cast_target_tests {
    use world_core::scripts::{CreatureScript, SpellScript};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        SPELL_SOULFLAYER_THRASH, SPELL_SUMMON_ILLUSION_1, SPELL_SUMMON_ILLUSION_3, SoulflayerAi,
        SummonNightmareIllusion,
    };

    /// A Soulflayer (11359) and Hazza'rah (15083).
    const NPC_SOULFLAYER: u32 = 11_359;
    const NPC_HAZZARAH: u32 = 15_083;

    /// A marker aura on `target` standing in for `id`, so the unit it lands on shows.
    fn marker(id: u32, target: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        // `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE`.
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [target, 0, 0];
        spell.apply_aura = [22, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell
    }

    /// A Soulflayer that rolled Thrash casts it NAMING itself: an exclude-caster stand-in aimed at
    /// its caster that way is refused, whatever the roll. upstream: `zulgurubScripts.cpp`
    /// `npc_soulflayerAI` — `DoCastSpellIfCan(m_creature, m_uiRandomBuffAbility, CAST_TRIGGERED |
    /// CAST_AURA_NOT_PRESENT)` → classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4902-4908).
    #[tokio::test]
    async fn a_soulflayers_thrash_names_the_soulflayer() {
        for _ in 0..48 {
            let mut thrash = marker(SPELL_SOULFLAYER_THRASH, 1);
            thrash.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
            let mut map = ScriptHarness::new()
                .with_map_id(309, 1)
                .with_spells([thrash]);
            let soulflayer = map.spawn_creature(NPC_SOULFLAYER, |_| {});

            SoulflayerAi::default().reset(&mut map.ctx(soulflayer));

            assert!(
                map.aura_casters(soulflayer, SPELL_SOULFLAYER_THRASH)
                    .is_empty(),
                "CastSpell(m_creature) of an exclude-caster spell is refused"
            );
        }
    }

    /// Summon Nightmare Illusions fans its two extra summons out at NO unit: unit-target stand-ins
    /// have nothing to land on. upstream: `zulgurubScripts.cpp` `SummonNightmareIllusion` —
    /// `caster->CastSpell(nullptr, SPELL_SUMMON_ILLUSION_1 / _3, TRIGGERED_OLD_TRIGGERED)` →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (check targets, :5076-5079).
    #[tokio::test]
    async fn the_extra_illusion_summons_name_no_unit() {
        let mut map = ScriptHarness::new().with_map_id(309, 1).with_spells([
            marker(SPELL_SUMMON_ILLUSION_1, TARGET_UNIT),
            marker(SPELL_SUMMON_ILLUSION_3, TARGET_UNIT),
        ]);
        let hazzarah = map.spawn_creature(NPC_HAZZARAH, |_| {});

        SummonNightmareIllusion.on_effect(&mut map.ctx(hazzarah), hazzarah);

        for spell in [SPELL_SUMMON_ILLUSION_1, SPELL_SUMMON_ILLUSION_3] {
            assert!(
                map.aura_casters(hazzarah, spell).is_empty(),
                "CastSpell(nullptr) names no unit for a unit-target spell"
            );
        }
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// A self aura with a visual, so any cast of it that goes off is seen (`SMSG_SPELL_GO`).
    fn visible_self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.spell_visual = 1;
        spell
    }

    /// Venoxis's Virulent Poison proc, a Bat Rider's and a Soulflayer's Thrash go out only while
    /// the creature lacks them.
    /// upstream: `boss_venoxis.cpp` (`DoCastSpellIfCan(nullptr, SPELL_VIRULENT_POISON_PROC,
    /// CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`), `boss_jeklik.cpp`
    /// `npc_gurubashi_bat_riderAI::Reset` (`SPELL_THRASH`, the same flags), `zulgurubScripts.cpp`
    /// `npc_soulflayerAI` (`DoCastSpellIfCan(m_creature, SPELL_THRASH, CAST_TRIGGERED |
    /// CAST_AURA_NOT_PRESENT)`)
    #[tokio::test]
    async fn zulgurub_buffs_are_cast_only_while_absent() {
        type Cast = fn(&mut ScriptCtx<'_>);
        let cases: [(u32, Cast); 3] = [
            (SPELL_VIRULENT_POISON_PROC, |ctx| {
                VenoxisAi::default().update(ctx, 100);
            }),
            (SPELL_BAT_RIDER_THRASH, |ctx| {
                BatRiderAi::default().reset(ctx);
            }),
            (SPELL_SOULFLAYER_THRASH, |ctx| {
                SoulflayerAi::default().reset(ctx);
            }),
        ];
        for (spell, cast) in cases {
            let mut map = ScriptHarness::new().with_map_id(309, 1).with_spells([
                visible_self_aura(spell),
                visible_self_aura(SPELL_SNAKE_FORM),
            ]);
            let player = map.spawn_player();
            let unit = map.spawn_creature(NPC_BAT_RIDER, |creature| {
                creature.faction = 14;
                creature.max_health = 1_000;
                creature.health = 400;
            });
            map.engage(unit, player);
            map.apply_aura(unit, unit, spell);
            let _ = map.sent_opcodes(player);

            cast(&mut map.ctx(unit));

            assert!(
                map.spell_go_targets(player, spell).is_empty(),
                "{spell}: the aura already up keeps the cast from going out"
            );
        }
    }
}
