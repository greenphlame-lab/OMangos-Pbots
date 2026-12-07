//! Naxxramas boss scripts (the C++ `naxxramas/` tree).
//!
//! These bosses run their ability rotations through the data-driven creature spell-list engine
//! (ADR 0009 — `creature_template.spelllist`), so a boss `CreatureScript` here owns only the
//! *special mechanics* the list cannot express. Ported so far:
//!
//! - **Patchwerk** (`boss_patchwerk`): the aggro/slay/death lines, the soft enrage at 5% health,
//!   the 7-minute hard berserk (which swaps his spell list to the Slimebolt-laced berserk set), and
//!   the Hateful Strike Primer spell script that redirects each primed strike to the highest-health
//!   target among his top four threat entries within melee reach.
//! - **Grand Widow Faerlina** (`boss_faerlina`): the aggro/slay/death lines and the random enrage
//!   shout when her list casts Frenzy (28798), via the spell-list `on_spell_cast` hook. Her whole
//!   rotation (Poison Bolt Volley / Rain of Fire / Enrage) is the data-driven list. Widow's Embrace
//!   (28732) — cast onto her by a *mind-controlled* Worshipper — is ported ([`WidowEmbrace`]): the
//!   worshipper suicides and the hit strips her Enrage (+ the 28797 self-cast). Her own leash resets
//!   her above z = 266 (`leashing_check`).
//! - **Anub'Rekhan** (`boss_anubrekhan`): the aggro/slay lines, the Double Attack + Anub'Rekhan
//!   self-auras, the Crypt Guard summon armed three seconds after each Locust Swarm (via the
//!   spell-list `on_spell_cast` hook), and his one-time five-line approach greeting — driven by the
//!   new [`DialogueHelper`](crate::dialogue) and started when his door (`go_anub_door`) is opened.
//!   His Impale / Locust Swarm / corpse-scarab rotation is the data-driven list.
//! - **Loatheb** (`boss_loatheb`): the 5-minute soft enrage (swapping to his faster phase-2 list),
//!   the Spore adds (each summoned spore turns on him), and the Corrupted Mind spell script that
//!   triggers a class-specific healing-lockout on each struck healer. His
//!   Poison-Aura / Inevitable-Doom rotation is the data-driven list.
//! - **Grobbulus** (`boss_grobbulus`): the Slime Stream leash he casts while his tank is out of
//!   melee, the Fallout Slime he summons on every player his Slime Spray hits, and the Mutating
//!   Injection aura that bursts into an Embalming Cloud (on expiry) or a Mutagen Explosion (on any
//!   other removal: dispel, death, cancel) plus a Poison Cloud. His
//!   Slime Spray / Poison Cloud / Mutating Injection / Berserk rotation is the data-driven list.
//! - **Noth the Plaguebringer** (`boss_noth`): his ground phase (Curse / Blink from the list, with
//!   each Blink triggering Cripple and a threat reset, plus the Summon Skeletons aura that fans out
//!   Plagued Warriors) alternating with three balcony phases where he goes immune and immobile and
//!   rains down waves of Plagued Champions / Guardians / Constructs, returning early once a wave is
//!   cleared. Each retreat teleports him up to the balcony ledge (29216) — immune, unselectable and
//!   suspended — and 29231 brings him back down.
//!
//! - **Maexxna** (`boss_maexxna`): a `BossAI` whose whole rotation (Web Spray / Poison Shock /
//!   Necrotic Poison / Web Wrap / Summon Spiderling / Enrage) is the data-driven list — the script
//!   owns only the Double Attack self-buff and bringing each summoned Spiderling into the fight.
//!   Her **Web Wrap player-yank subsystem is ported** ([`WebWrapMaexxna`] 28673 → [`WebWrapMessage`]
//!   29280-29287 → [`WebWrapAi`] / [`ClearWebWrap`]), adapted to the 1.12 data: the message spells
//!   target-38-resolve (via type-3 spawn-guid `spell_script_target`) onto the wall-anchor World
//!   Triggers, the anchor reels the player in with the distance-banded pull (`SPELL_EFFECT_PULL_TOWARDS`,
//!   124), and the freeable Web Wrap NPC (16486 — a scriptable entry, unlike the generic anchor) holds
//!   the player and clears the wrap on its death (or self-clears if the player dies first). The
//!   upstream invisible-man sync delay is collapsed into the message-spell cast.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/`
//! [`boss_patchwerk`], [`boss_faerlina`], [`boss_anubrekhan`], [`boss_loatheb`], [`boss_grobbulus`],
//! [`boss_noth`], [`boss_maexxna`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::auras::{AURA_FEIGN_DEATH, AURA_MOD_STUN};
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerPlayer, AuraRemoveMode, AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL,
    ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, EventScript, GoUseScript,
    MapEffect, MapScript, POINT_MOTION_TYPE, SpellScript,
};
use world_core::spells::partial_trigger_flag;
use world_core::world::{EventCtx, RangeModeType, ScriptCtx, TempSpawn};

use crate::base::combat_ai::{KillReaction, OnKillReactions};
use crate::dialogue::{DialogueHelper, DialogueStep};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// `TYPE_PATCHWERK` — the encounter slot on the Naxxramas instance. `map_set_data(TYPE_PATCHWERK, ...)`
/// routes to [`InstanceNaxxramas::set_data`], which records the encounter state and drives the wing
/// doors. upstream: naxxramas.h.
const TYPE_PATCHWERK: u32 = 9;

// upstream: the `boss_patchwerk` `enum` (broadcast_text ids + spells + spell-list ids).
const SAY_AGGRO1: u32 = 13_068;
const SAY_AGGRO2: u32 = 13_069;
const SAY_SLAY: u32 = 13_071;
/// upstream: `boss_patchwerk.cpp` `AddOnKillText(SAY_SLAY)`.
const PATCHWERK_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_SLAY)];
const SAY_DEATH: u32 = 13_070;
const EMOTE_GENERIC_BERSERK: u32 = 4_428;
const EMOTE_GENERIC_ENRAGED: u32 = 2_384;

/// The strike itself, cast at the chosen target (the primer 28307 — bound in `lib.rs` — drives it).
const SPELL_HATEFULSTRIKE: u32 = 28_308;
/// The soft enrage at 5% health.
const SPELL_ENRAGE: u32 = 28_131;
/// The hard berserk at 7 minutes.
const SPELL_BERSERK: u32 = 26_662;

/// His normal ability rotation. upstream: `SPELLSET_NORMAL`.
const SPELLSET_NORMAL: u32 = 1_602_801;
/// The berserk rotation (adds Slimebolt). upstream: `SPELLSET_BERSERK`.
const SPELLSET_BERSERK: u32 = 1_602_802;

/// The hard berserk timer. upstream: `7u * MINUTE * IN_MILLISECONDS`.
const BERSERK_MS: u32 = 7 * 60 * 1_000;
/// The soft-enrage health threshold (5%). upstream: `GetHealthPercent() < 5.0f`.
const ENRAGE_HEALTH_PCT: f32 = 0.05;
/// How many top-threat entries Hateful Strike considers. upstream: the `i < 4` cap.
const HATEFUL_STRIKE_THREAT_DEPTH: usize = 4;

/// upstream: `boss_patchwerkAI`.
#[derive(Default)]
pub struct PatchwerkAi {
    /// Time left until the hard berserk.
    berserk_ms: u32,
    /// Whether the soft 5% enrage has fired (it is one-shot).
    enraged: bool,
    /// Whether the hard berserk has fired (it is one-shot and swaps the spell list).
    berserked: bool,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl CreatureScript for PatchwerkAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.berserk_ms = BERSERK_MS;
        self.enraged = false;
        self.berserked = false;
        self.on_kill = OnKillReactions::default();
        // Back to the normal rotation after a wipe. upstream: Reset → SetSpellList(SPELLSET_NORMAL).
        ctx.set_spell_list(SPELLSET_NORMAL);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_PATCHWERK, ENCOUNTER_IN_PROGRESS);
        let line = if rand::random::<bool>() {
            SAY_AGGRO1
        } else {
            SAY_AGGRO2
        };
        ctx.broadcast_text(line, None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &PATCHWERK_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_PATCHWERK, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_DEATH, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Soft enrage at 5% health (one-shot, checked every tick like the timerless action).
        if !self.enraged && ctx.health_pct() < ENRAGE_HEALTH_PCT && ctx.cast(me, SPELL_ENRAGE) {
            ctx.broadcast_text(EMOTE_GENERIC_ENRAGED, None);
            self.enraged = true;
        }
        // Hard berserk at 7 minutes (one-shot; swaps to the Slimebolt-laced spell list).
        if !self.berserked {
            if self.berserk_ms <= diff {
                if ctx.cast(me, SPELL_BERSERK) {
                    ctx.broadcast_text(EMOTE_GENERIC_BERSERK, None);
                    ctx.set_spell_list(SPELLSET_BERSERK);
                    self.berserked = true;
                }
            } else {
                self.berserk_ms -= diff;
            }
        }
    }
}

/// Hateful Strike Primer (28307) — the data-driven primer the spell list casts on Patchwerk
/// himself. Its effect redirects the real Hateful Strike (28308) to the highest-current-health unit
/// among his top four threat entries that he can reach in melee — the off-tank mechanic.
///
/// upstream: `spell_patchwerk_hatefulstrike` (`SCHEME_HIGHEST_HP` filter + the top-4-threat /
/// `CanReachWithMeleeAttack` `OnCheckTarget`).
pub struct HatefulStrikePrimer;

impl SpellScript for HatefulStrikePrimer {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // The primer is cast on the caster himself (hardcoded `none` target), so `ctx.me` is
        // Patchwerk and his threat list / melee reach drive the redirect.
        let target = ctx
            .threat_list_ordered()
            .into_iter()
            .take(HATEFUL_STRIKE_THREAT_DEPTH)
            .filter(|&guid| ctx.can_reach_melee(guid))
            .max_by_key(|&guid| ctx.unit_health(guid));
        if let Some(target) = target {
            // An untriggered cast: checked, announced and timed like any other. upstream:
            // `caster->CastSpell(unitTarget, SPELL_HATEFULSTRIKE, TRIGGERED_NONE)`.
            ctx.creature_cast(caster, target, SPELL_HATEFULSTRIKE);
        }
    }
}

/// `TYPE_FAERLINA` — Grand Widow Faerlina's encounter slot. upstream: naxxramas.h.
const TYPE_FAERLINA: u32 = 1;

// upstream: the `boss_faerlina` `enum` (broadcast_text ids + spells).
const SAY_AGGRO_1: u32 = 12_856;
const SAY_ENRAGE_1: u32 = 12_857;
const SAY_ENRAGE_2: u32 = 12_858;
const SAY_ENRAGE_3: u32 = 12_859;
const SAY_SLAY_1: u32 = 12_854;
const SAY_SLAY_2: u32 = 12_855;
/// upstream: `boss_faerlina.cpp` `AddOnKillText(SAY_SLAY_1, SAY_SLAY_2)`.
const FAERLINA_ON_KILL: [KillReaction; 2] = [
    KillReaction::Text(SAY_SLAY_1),
    KillReaction::Text(SAY_SLAY_2),
];
const SAY_FAERLINA_DEATH: u32 = 12_853;
/// Frenzy/Enrage — cast from her spell list; her `on_spell_cast` reacts with a shout.
const SPELL_FAERLINA_ENRAGE: u32 = 28_798;
/// The self-cast she answers a Widow's Embrace with (the enrage/volley cooldown handler).
/// upstream: `SPELL_WIDOWS_EMBRACE_CD` (28797).
const SPELL_WIDOWS_EMBRACE_CD: u32 = 28_797;
/// The embracing worshipper's suicide. upstream: `SPELL_INSTAKILL_SELF` (28748).
const SPELL_INSTAKILL_SELF: u32 = 28_748;

/// upstream: `boss_faerlinaAI`. She has no scripted combat actions — her whole rotation (Poison Bolt
/// Volley, Rain of Fire, Enrage) is the data-driven spell list — so the script owns only the lines.
#[derive(Default)]
pub struct FaerlinaAi {
    /// upstream: `AddOnKillText(SAY_SLAY_1, SAY_SLAY_2)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

/// Above this altitude Faerlina is outside her room and resets. upstream: `boss_faerlina.cpp`
/// `resetZ`.
const FAERLINA_RESET_Z: f32 = 266.0;

impl CreatureScript for FaerlinaAi {
    fn leashing_check(&self, _respawn: (f32, f32, f32), _x: f32, _y: f32, z: f32) -> Option<bool> {
        // upstream: the constructor's `SetLeashingCheck` → `z > resetZ`.
        Some(z > FAERLINA_RESET_Z)
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_FAERLINA, ENCOUNTER_IN_PROGRESS);
        ctx.broadcast_text(SAY_AGGRO_1, None);
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: the inherited `BossAI::Reset` → `CombatAI::Reset` (`m_onKillCooldown = false`).
        *self = FaerlinaAi::default();
    }

    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &FAERLINA_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_FAERLINA, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_FAERLINA_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe reopens her web: the instance latches the seal on pull, so without this FAIL the
        // latch desyncs and the eventual death toggle would slam the still-open web shut. upstream:
        // boss_faerlina.cpp `boss_faerlinaAI : BossAI` → `EnterEvadeMode` → `SetData(TYPE_FAERLINA,
        // FAIL)`.
        ctx.map_set_data(TYPE_FAERLINA, ENCOUNTER_FAIL);
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // She shouts when her list fires Enrage. upstream: boss_faerlinaAI::OnSpellCast.
        if spell == SPELL_FAERLINA_ENRAGE {
            let line = match urand(0, 2) {
                0 => SAY_ENRAGE_1,
                1 => SAY_ENRAGE_2,
                _ => SAY_ENRAGE_3,
            };
            ctx.broadcast_text(line, None);
        }
    }
}

/// Widow's Embrace (28732) — the encounter's counterplay: a mind-controlled Worshipper sacrifices
/// itself onto Faerlina (the spell's script target), stripping her Enrage and buying the raid a
/// poison-volley window. The spell-effect half suicides the caster; the aura half (28732's effect-0
/// aura on Faerlina, applied by the data engine) removes her Enrage and answers with the 28797
/// self-cast on application.
///
/// upstream: `boss_faerlina.cpp` `WidowEmbrace` (`OnEffectExecute` `EFFECT_INDEX_1` → 28748;
/// `OnApply` → remove 28798 + cast 28797), registered as `spell_faerlina_widow_embrace` for both.
pub struct WidowEmbrace;

impl SpellScript for WidowEmbrace {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // The worshipper's sacrifice. upstream: `caster->CastSpell(nullptr, SPELL_INSTAKILL_SELF,
        // TRIGGERED_OLD_TRIGGERED)`.
        ctx.creature_cast_triggered_untargeted(caster, SPELL_INSTAKILL_SELF);
    }
}

impl AuraScript for WidowEmbrace {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // Faerlina (the aura holder) loses her Enrage and starts the embrace cooldown handler.
        // upstream: `WidowEmbrace::OnApply` (apply-only; the removal side does nothing).
        ctx.remove_aura(SPELL_FAERLINA_ENRAGE);
        ctx.cast_triggered_untargeted(SPELL_WIDOWS_EMBRACE_CD);
    }
}

/// `TYPE_ANUB_REKHAN` — his encounter slot. upstream: naxxramas.h.
const TYPE_ANUB_REKHAN: u32 = 0;

// upstream: the `boss_anubrekhan` `enum` (broadcast_text ids + spells).
const SAY_ANUB_AGGRO_1: u32 = 13_000;
const SAY_ANUB_AGGRO_2: u32 = 13_002;
const SAY_ANUB_AGGRO_3: u32 = 13_003;
const SAY_ANUB_SLAY: u32 = 13_005;
/// upstream: `boss_anubrekhan.cpp` `AddOnKillText(SAY_SLAY)`.
const ANUB_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_ANUB_SLAY)];
/// His five-line approach greeting (broadcast texts). upstream: `SAY_GREET1..5`.
const SAY_ANUB_GREET1: i32 = 13_004;
/// The notify code his door sends to start the greeting. (Our stand-in for the door reaching his AI.)
const EVENT_ANUB_START_INTRO: u32 = 1;
/// How far his door (`go_anub_door`, GO 181126 — bound in `lib.rs`) looks for Anub'Rekhan to greet
/// (instance-wide, like the stored-guid lookup).
const ANUB_DOOR_RANGE: f32 = 200.0;

/// His approach greeting, played once when a party opens his door. upstream: `introDialogue` (all five
/// lines spoken by Anub'Rekhan himself, the last with a 0 timer that ends it).
const ANUB_INTRO: [DialogueStep; 5] = [
    DialogueStep {
        text: SAY_ANUB_GREET1,
        speaker: NPC_ANUB_REKHAN,
        timer_ms: 7_000,
    },
    DialogueStep {
        text: 13_006,
        speaker: NPC_ANUB_REKHAN,
        timer_ms: 13_000,
    },
    DialogueStep {
        text: 13_007,
        speaker: NPC_ANUB_REKHAN,
        timer_ms: 11_000,
    },
    DialogueStep {
        text: 13_008,
        speaker: NPC_ANUB_REKHAN,
        timer_ms: 10_000,
    },
    DialogueStep {
        text: 13_009,
        speaker: NPC_ANUB_REKHAN,
        timer_ms: 0,
    },
];

/// His off-hand extra swing, self-applied. upstream: `SPELL_DOUBLE_ATTACK`.
const SPELL_DOUBLE_ATTACK: u32 = 18_943;
/// The aura that seeds corpse scarabs on the players who die near him. upstream: `SPELL_ANUB_AURA`.
const SPELL_ANUB_AURA: u32 = 29_103;
/// Locust Swarm — each cast arms the next Crypt Guard. upstream: `SPELL_LOCUSTSWARM`.
const SPELL_LOCUSTSWARM: u32 = 28_785;
/// Summons one Crypt Guard. upstream: `SPELL_SUMMON_GUARD`.
const SPELL_SUMMON_GUARD: u32 = 29_508;
/// Delay from a Locust Swarm to the Crypt Guard it summons. upstream: `ResetTimer(.., 3000)`.
const ANUB_SUMMON_DELAY_MS: u32 = 3_000;
/// The ten Corpse Scarabs a Crypt Guard's corpse raises (for Anub'Rekhan), and the corpse's fade
/// after it. upstream: `SummonCorpseScarabs` (spell 28864, `ForcedDespawn(2000)`).
const SPELL_SUMMON_CORPSE_SCARABS_10: u32 = 28_864;
const CRYPT_GUARD_CORPSE_DESPAWN_MS: u32 = 2_000;
/// The five Corpse Scarabs a raider holding Anub'Rekhan's Aura raises as he dies. upstream:
/// `SpellAuras.cpp` `case 29104` (spell 29105).
const SPELL_SUMMON_CORPSE_SCARABS_5: u32 = 29_105;
/// The debuff Anub'Rekhan's aura keeps on the raid, whose removal by death raises those scarabs.
/// upstream: `SpellAuras.cpp` `case 29104` (Anub'Rekhan Aura).
const SPELL_ANUB_REKHAN_AURA: u32 = 29_104;

/// upstream: `boss_anubrekhanAI`. His Impale / Locust Swarm / corpse-scarab rotation is the spell
/// list; the script owns the lines, the self-auras, the Locust-Swarm-armed Crypt Guard summon, and
/// his one-time approach greeting (driven by a [`DialogueHelper`], started when his door is opened).
pub struct AnubrekhanAi {
    /// Countdown to the Crypt Guard summon once a Locust Swarm has armed it (`None` = unarmed).
    summon_guard_ms: Option<u32>,
    /// His approach speech. upstream: `m_introDialogue`.
    intro: DialogueHelper,
    /// Whether the greeting has already played (it plays once). upstream: `m_hasDoneIntro`.
    intro_done: bool,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for AnubrekhanAi {
    fn default() -> Self {
        AnubrekhanAi {
            summon_guard_ms: None,
            intro: DialogueHelper::new(&ANUB_INTRO),
            intro_done: false,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl CreatureScript for AnubrekhanAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.summon_guard_ms = None;
        // upstream: `BossAI::Reset` → `CombatAI::Reset` (`m_onKillCooldown = false`).
        self.on_kill = OnKillReactions::default();
        // The greeting is once-per-instance (not reset here, like `m_hasDoneIntro`).
        // Double Attack is a permanent self-buff, cast only while he lacks it. upstream: Reset →
        // `DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // His door was opened: greet the party, once. upstream: `StartIntro` (guarded by
        // `m_hasDoneIntro`).
        if event == EVENT_ANUB_START_INTRO && !self.intro_done {
            self.intro_done = true;
            if let Some(step) = self.intro.start(SAY_ANUB_GREET1) {
                #[expect(
                    clippy::cast_sign_loss,
                    reason = "greeting ids are positive broadcast texts"
                )]
                ctx.broadcast_text(step.text as u32, None);
            }
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_ANUB_REKHAN, ENCOUNTER_IN_PROGRESS);
        let line = match urand(0, 2) {
            0 => SAY_ANUB_AGGRO_1,
            1 => SAY_ANUB_AGGRO_2,
            _ => SAY_ANUB_AGGRO_3,
        };
        ctx.broadcast_text(line, None);
        ctx.cast_with_flags(
            Some(ctx.me()),
            SPELL_ANUB_AURA,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &ANUB_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_ANUB_REKHAN, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Clear his Crypt Guards on reset. upstream: EnterEvadeMode → SPELL_DESPAWN_GUARDS.
        ctx.despawn_summons();
        // Reopen his door on a wipe: the seal-on-pull latch desyncs without the FAIL (latch
        // hygiene). upstream: boss_anubrekhan.cpp `boss_anubrekhanAI : BossAI` → `EnterEvadeMode`
        // → `SetData(TYPE_ANUB_REKHAN, FAIL)`.
        ctx.map_set_data(TYPE_ANUB_REKHAN, ENCOUNTER_FAIL);
    }

    fn on_spell_cast(&mut self, _ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // Each Locust Swarm arms the next Crypt Guard. upstream: OnSpellCast → ResetTimer.
        if spell == SPELL_LOCUSTSWARM {
            self.summon_guard_ms = Some(ANUB_SUMMON_DELAY_MS);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Every Crypt Guard — and every Corpse Scarab a guard's corpse raises for him — comes in
        // fighting. upstream: `JustSummoned` → `summoned->SetInCombatWithZone()`.
        ctx.creature_set_in_combat_with_zone(summon);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // Drive the approach greeting (it runs out of combat, before the pull). upstream:
        // `m_introDialogue.DialogueUpdate(diff)`.
        if let Some(step) = self.intro.update(diff) {
            #[expect(
                clippy::cast_sign_loss,
                reason = "greeting ids are positive broadcast texts"
            )]
            ctx.broadcast_text(step.text as u32, None);
        }
        if let Some(remaining) = self.summon_guard_ms {
            if remaining <= diff {
                let me = ctx.me();
                ctx.cast(me, SPELL_SUMMON_GUARD);
                self.summon_guard_ms = None;
            } else {
                self.summon_guard_ms = Some(remaining - diff);
            }
        }
    }
}

/// Summon Corpse Scarabs (28961) — his list's every-5-s cast on a dead Crypt Guard: the corpse raises
/// ten Corpse Scarabs on Anub'Rekhan's behalf (so his AI sends them in) and fades two seconds later.
/// A living target is spared. upstream: `SummonCorpseScarabs` (`spell_summon_corpse_scarabs`) —
/// `unitTarget->CastSpell(nullptr, 28864, TRIGGERED_OLD_TRIGGERED, nullptr, nullptr,
/// spell->GetTrueCaster()->GetObjectGuid())` + `ForcedDespawn(2000)`.
pub struct SummonCorpseScarabs;

impl SpellScript for SummonCorpseScarabs {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let corpse = ctx.me();
        if ctx.unit_alive(corpse) {
            return;
        }
        ctx.creature_cast_triggered_for_untargeted(corpse, SPELL_SUMMON_CORPSE_SCARABS_10, caster);
        if !corpse.is_player() {
            ctx.despawn_creature_after(corpse, CRYPT_GUARD_CORPSE_DESPAWN_MS);
        }
    }
}

/// Anub'Rekhan's Aura (29104) — the debuff his aura keeps on the raid: a player who dies holding it
/// raises five Corpse Scarabs. upstream: `SpellAuras.cpp` `Aura::HandleAuraDummy` (`case 29104`:
/// `if (m_removeMode == AURA_REMOVE_BY_DEATH && target->GetTypeId() == TYPEID_PLAYER)
/// target->CastSpell(target, 29105, TRIGGERED_OLD_TRIGGERED, nullptr, this)`).
pub struct AnubRekhanAura;

impl AuraScript for AnubRekhanAura {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // Triggered by this aura, so its caster (Anub'Rekhan) is the summon's original caster and
        // hears the scarabs rise.
        let holder = ctx.me();
        if mode == AuraRemoveMode::Death && holder.is_player() {
            ctx.creature_cast_triggered_by_aura_at_self(
                holder,
                SPELL_SUMMON_CORPSE_SCARABS_5,
                SPELL_ANUB_REKHAN_AURA,
                caster,
            );
        }
    }
}

/// `go_anub_door` (GO 181126): opening Anub'Rekhan's door greets him into his approach speech —
/// unless his fight is already under way or done. upstream: `GOUse_go_anub_door`.
pub struct AnubDoor;

impl GoUseScript for AnubDoor {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let state = ctx.map_get_data(TYPE_ANUB_REKHAN);
        if state == ENCOUNTER_IN_PROGRESS || state == ENCOUNTER_DONE {
            return false;
        }
        if let Some(anub) = ctx.nearest_creature(NPC_ANUB_REKHAN, ANUB_DOOR_RANGE) {
            ctx.notify(anub, EVENT_ANUB_START_INTRO);
        }
        false
    }
}

/// `TYPE_LOATHEB` — his encounter slot. upstream: naxxramas.h.
const TYPE_LOATHEB: u32 = 5;
/// The Spore add summoned by his list (turns on Loatheb when it appears). upstream: `NPC_SPORE`.
const NPC_SPORE: u32 = 16_286;
/// His normal rotation. upstream: `SPELLSET_LOATHEB`.
const SPELLSET_LOATHEB: u32 = 1_601_101;
/// His faster post-enrage rotation. upstream: `SPELLSET_LOATHEB_P2`.
const SPELLSET_LOATHEB_P2: u32 = 1_601_102;
/// The soft-enrage timer. upstream: `AddCombatAction(LOATHEB_SOFT_ENRAGE, 5min)`.
const LOATHEB_ENRAGE_MS: u32 = 5 * 60 * 1_000;

// upstream: `CorruptedMind` — the class-specific healing-lockout each Corrupted Mind triggers.
const CLASS_PALADIN: u8 = 2;
const CLASS_PRIEST: u8 = 5;
const CLASS_SHAMAN: u8 = 7;
const CLASS_DRUID: u8 = 11;
const SPELL_CORRUPTED_MIND_PALADIN: u32 = 29_196;
const SPELL_CORRUPTED_MIND_PRIEST: u32 = 29_185;
const SPELL_CORRUPTED_MIND_SHAMAN: u32 = 29_198;
const SPELL_CORRUPTED_MIND_DRUID: u32 = 29_194;

/// upstream: `boss_loathebAI`. His Poison Aura / Summon Spore / Corrupted Mind / Inevitable Doom
/// rotation is the spell list; the script owns the soft enrage (list swap) and the spore aggro.
#[derive(Default)]
pub struct LoathebAi {
    /// Time left until the soft enrage swaps him to his faster list.
    enrage_ms: u32,
    /// Whether the soft enrage has fired.
    enraged: bool,
}

impl CreatureScript for LoathebAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.enrage_ms = LOATHEB_ENRAGE_MS;
        self.enraged = false;
        ctx.set_spell_list(SPELLSET_LOATHEB);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_LOATHEB, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_LOATHEB, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe reopens his door: the seal-on-pull latch desyncs without the FAIL (latch hygiene).
        // upstream: boss_loatheb.cpp `boss_loathebAI : BossAI` → `EnterEvadeMode` →
        // `SetData(TYPE_LOATHEB, FAIL)`.
        ctx.map_set_data(TYPE_LOATHEB, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A freshly-summoned spore turns on Loatheb. upstream: JustSummoned → AttackStart(m_creature).
        if entry == NPC_SPORE {
            let me = ctx.me();
            ctx.start_attack(summon, me);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The soft enrage is a combat action: its timer only runs while he fights (re-armed by
        // the evade's Reset). upstream: `AddCombatAction(LOATHEB_SOFT_ENRAGE, 5min)` under
        // `CombatAI::UpdateAI`'s `SelectHostileTarget` gate.
        if ctx.victim().is_none() {
            return;
        }
        if !self.enraged {
            if self.enrage_ms <= diff {
                ctx.set_spell_list(SPELLSET_LOATHEB_P2);
                self.enraged = true;
            } else {
                self.enrage_ms -= diff;
            }
        }
    }
}

/// Corrupted Mind (29201) — its dummy effect triggers a class-specific healing-lockout aura on each
/// struck healer (paladin/priest/shaman/druid); other classes are unaffected.
///
/// upstream: `spell_loatheb_corrupted_mind`.
pub struct CorruptedMind;

impl SpellScript for CorruptedMind {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        let spell = match ctx.unit_class(target) {
            CLASS_PALADIN => SPELL_CORRUPTED_MIND_PALADIN,
            CLASS_PRIEST => SPELL_CORRUPTED_MIND_PRIEST,
            CLASS_SHAMAN => SPELL_CORRUPTED_MIND_SHAMAN,
            CLASS_DRUID => SPELL_CORRUPTED_MIND_DRUID,
            _ => return,
        };
        ctx.creature_cast_triggered(caster, target, spell);
    }
}

/// `TYPE_GROBBULUS` — his encounter slot. upstream: naxxramas.h.
const TYPE_GROBBULUS: u32 = 10;

// upstream: the `boss_grobbulus` `enum` (spells).
/// The leash he casts to drag a tank who has run out of melee back. upstream: `SPELL_SLIME_STREAM`.
const SPELL_SLIME_STREAM: u32 = 28_137;
/// The cone whose every player hit spawns a Fallout Slime. upstream: `SPELL_SLIME_SPRAY`.
const SPELL_SLIME_SPRAY: u32 = 28_157;
/// The Fallout Slime summoned on a Slime Spray victim. upstream: `SPELL_SUMMON_FALLOUT_SLIME`.
const SPELL_SUMMON_FALLOUT_SLIME: u32 = 28_218;
/// Burst left when Mutating Injection expires. upstream: `SPELL_EMBALMING_CLOUD`.
const SPELL_EMBALMING_CLOUD: u32 = 28_322;
/// Burst left when Mutating Injection leaves any way but expiry. upstream: `SPELL_MUTAGEN_EXPLOSION`.
const SPELL_MUTAGEN_EXPLOSION: u32 = 28_206;
/// The lingering cloud either Mutating Injection removal leaves. upstream: `SPELL_POISON_CLOUD`.
const SPELL_GROBBULUS_POISON_CLOUD: u32 = 28_240;
/// The injection whose removal leaves those bursts. upstream: `spell_grobbulus_mutating_injection`
/// (28169 - Mutating Injection).
const SPELL_MUTATING_INJECTION: u32 = 28_169;
/// How often the Slime Stream leash re-casts while the tank is out of reach.
const SLIME_STREAM_RECAST_MS: u32 = 5_000;

/// upstream: `boss_grobbulusAI`. His Slime Spray / Poison Cloud / Mutating Injection / Berserk
/// rotation is the spell list; the script owns the Slime Stream leash and the Fallout Slime summon.
#[derive(Default)]
pub struct GrobbulusAi {
    /// Countdown to the next Slime Stream while the tank is out of melee (`0` = cast now).
    slime_stream_ms: u32,
}

impl CreatureScript for GrobbulusAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.slime_stream_ms = 0;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GROBBULUS, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GROBBULUS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Clear his Fallout Slimes on reset. upstream: EnterEvadeMode → SPELL_DESPAWN_SUMMONS.
        ctx.despawn_summons();
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // Each player his Slime Spray cone hits gets a Fallout Slime. upstream: SpellHitTarget.
        if spell == SPELL_SLIME_SPRAY && target.is_player() {
            ctx.cast_triggered(target, SPELL_SUMMON_FALLOUT_SLIME);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // While the tank cannot be reached in melee, drag them back with Slime Stream.
        // upstream: the GROBBULUS_CHECK_MELEE / GROBBULUS_SLIME_STREAM out-of-reach dance.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if ctx.can_reach_melee(victim) {
            self.slime_stream_ms = 0;
        } else if self.slime_stream_ms <= diff {
            ctx.cast_triggered_untargeted(SPELL_SLIME_STREAM);
            self.slime_stream_ms = SLIME_STREAM_RECAST_MS;
        } else {
            self.slime_stream_ms -= diff;
        }
    }
}

/// Mutating Injection (28169) — when it leaves the player it bursts: an Embalming Cloud if it ran
/// its course, a Mutagen Explosion on any other removal (dispel, the holder's death, a cancel), and
/// always a Poison Cloud. Both branches
/// are live: `Spell::EffectDispel` / `EffectDispelMechanic` produce [`AuraRemoveMode::Dispel`] on
/// the stack that empties the holder, so the raid's choice to dispel Grobbulus's injection early is
/// the choice between the two bursts — which is the whole encounter mechanic.
///
/// upstream: `spell_grobbulus_mutating_injection`.
pub struct MutatingInjection;

impl AuraScript for MutatingInjection {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // Each burst is triggered by the injection, so Grobbulus (its caster) is their original
        // caster.
        let holder = ctx.me();
        let burst = if mode == AuraRemoveMode::Expire {
            SPELL_EMBALMING_CLOUD
        } else {
            SPELL_MUTAGEN_EXPLOSION
        };
        ctx.creature_cast_triggered_by_aura_at_self(
            holder,
            burst,
            SPELL_MUTATING_INJECTION,
            caster,
        );
        ctx.creature_cast_triggered_by_aura_at_self(
            holder,
            SPELL_GROBBULUS_POISON_CLOUD,
            SPELL_MUTATING_INJECTION,
            caster,
        );
    }
}

/// `TYPE_NOTH` — his encounter slot. upstream: naxxramas.h.
const TYPE_NOTH: u32 = 3;
/// His Plagued Warrior ground add (does not count toward the balcony-wave clear). upstream:
/// `NPC_PLAGUED_WARRIOR`.
const NPC_PLAGUED_WARRIOR: u32 = 16_984;

// upstream: the `boss_noth` `enum` (broadcast_text ids + spells).
const SAY_NOTH_AGGRO_1: u32 = 13_061;
const SAY_NOTH_AGGRO_2: u32 = 13_062;
const SAY_NOTH_AGGRO_3: u32 = 13_063;
const SAY_NOTH_SUMMON: u32 = 13_067;
const SAY_NOTH_SLAY_1: u32 = 13_065;
const SAY_NOTH_SLAY_2: u32 = 13_066;
/// Both slay lines. Upstream registers `AddOnKillText(SAY_SLAY1, SAY_SLAY1)`, so his second line
/// is never said; see `UPSTREAM_BUGS.md` (Noth's second slay line is never said).
const NOTH_ON_KILL: [KillReaction; 2] = [
    KillReaction::Text(SAY_NOTH_SLAY_1),
    KillReaction::Text(SAY_NOTH_SLAY_2),
];
const SAY_NOTH_DEATH: u32 = 13_064;

/// The blinks his list casts; each triggers Cripple + a threat reset. upstream: `SPELL_BLINK_*`.
const SPELL_NOTH_BLINKS: [u32; 4] = [29_208, 29_209, 29_210, 29_211];
/// The area debuff a blink lands. upstream: `SPELL_CRIPPLE`.
const SPELL_CRIPPLE: u32 = 29_212;
/// Makes Noth untouchable on the balcony. upstream: `SPELL_IMMUNE_ALL`.
const SPELL_IMMUNE_ALL: u32 = 29_230;
/// Teleports him up to the balcony ledge (`spell_target_position` 533: 2633.49, -3529.56,
/// 274.11). upstream: `SPELL_TELEPORT`.
const SPELL_NOTH_TELEPORT: u32 = 29_216;
/// Teleports him back down to the room (`spell_target_position` 533: 2685.06, -3502.37, 261.32).
/// upstream: `SPELL_TELEPORT_RETURN`.
const SPELL_NOTH_TELEPORT_RETURN: u32 = 29_231;
/// The periodic aura that fans out Plagued Warriors in the ground phase. upstream:
/// `SPELL_SUMMON_SKELETONS`.
const SPELL_SUMMON_SKELETONS: u32 = 29_252;
/// The three Plagued Warrior summons the Summon Skeletons aura casts. upstream:
/// `SPELL_SUMMON_WARRIOR_*`.
const SPELL_SUMMON_WARRIORS: [u32; 3] = [29_247, 29_248, 29_249];

// Balcony-wave summons, by corner (upstream's `spellSummon*List`).
const SPELL_CHAMP_SW: [u32; 2] = [29_217, 29_227];
const SPELL_CHAMP_NW: [u32; 2] = [29_224, 29_225];
const SPELL_CHAMP_NE: [u32; 2] = [29_258, 29_262];
const SPELL_CHAMP_WEST: [u32; 4] = [29_255, 29_257, 29_267, 29_238];
const SPELL_GUARD_NENW: [u32; 2] = [29_226, 29_239];
const SPELL_GUARD_SW: [u32; 2] = [29_256, 29_268];
/// NE / West Plagued Construct summons used on the third balcony wave. upstream:
/// `SPELL_SUMMON_CONSTR02` / `SPELL_SUMMON_CONSTR01`.
const SPELL_CONSTRUCT_NE: u32 = 29_240;
const SPELL_CONSTRUCT_WEST: u32 = 29_269;

// upstream: the `boss_noth` timers.
const NOTH_GROUND_SUMMON_INITIAL_MS: u32 = 12_000;
const NOTH_GROUND_SUMMON_REPEAT_MS: u32 = 30_000;
const NOTH_BALCONY_FIRST_MS: u32 = 90_000;
const NOTH_BALCONY_FIRST_WAVE_MS: u32 = 10_000;

/// Picks a random spell from a corner pool. upstream: `list[urand(0, size - 1)]`.
fn pick(pool: &[u32]) -> u32 {
    use rand::seq::IndexedRandom;
    pool.choose(&mut rand::rng()).copied().unwrap_or(0)
}

/// upstream: `boss_nothAI`. His Curse / Blink rotation is the data-driven list; the script owns the
/// Summon Skeletons ground summon, the blink follow-ups, and the three balcony retreat phases.
pub struct NothAi {
    /// Whether he is on the balcony (immune + suspended, raining down waves).
    on_balcony: bool,
    /// Which balcony cycle he has entered (0 = none yet, 1..=3).
    balcony_cycle: u8,
    /// Which sub-wave the current balcony has summoned (0 = none yet).
    sub_wave: u8,
    /// Living balcony-wave adds, for the early-return-on-clear check.
    waves_alive: u32,
    /// Countdown to the next summon action (ground skeletons or a balcony wave).
    summon_ms: u32,
    /// Countdown to the next balcony retreat (`None` once the third has been used).
    balcony_ms: Option<u32>,
    /// Countdown to returning from the balcony (`None` while on the ground).
    return_ms: Option<u32>,
    /// upstream: `AddOnKillText(SAY_SLAY1, SAY_SLAY1)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for NothAi {
    fn default() -> Self {
        NothAi {
            on_balcony: false,
            balcony_cycle: 0,
            sub_wave: 0,
            waves_alive: 0,
            summon_ms: NOTH_GROUND_SUMMON_INITIAL_MS,
            balcony_ms: Some(NOTH_BALCONY_FIRST_MS),
            return_ms: None,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl NothAi {
    /// Teleports up to the balcony: immune, unselectable, suspended, and scheduling its waves +
    /// return. `false` when the teleport could not be cast (he is mid-cast) — the caller retries
    /// next tick. upstream: `ExecuteAction(NOTH_PHASE_BALCONY)` (`DoCastSpellIfCan(SPELL_TELEPORT)
    /// == CAST_OK` gate, `SPELL_IMMUNE_ALL`, `UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER`).
    fn enter_balcony(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        let me = ctx.me();
        if !ctx.cast(me, SPELL_NOTH_TELEPORT) {
            return false;
        }
        self.balcony_cycle += 1;
        ctx.cast_triggered_untargeted(SPELL_IMMUNE_ALL);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_combat_script(true);
        self.on_balcony = true;
        self.sub_wave = 0;
        self.waves_alive = 0;
        // Balcony lasts 70s / 97s / 120s across the three cycles. upstream: the PHASE_SKELETON cases.
        self.return_ms = Some(match self.balcony_cycle {
            1 => 70_000,
            2 => 97_000,
            _ => 120_000,
        });
        self.summon_ms = NOTH_BALCONY_FIRST_WAVE_MS;
        self.balcony_ms = None;
        true
    }

    /// Teleports back down to the ground: drops immunity and the unselectable flags, resumes, and
    /// schedules the next retreat (if any). `false` when the return teleport could not be cast —
    /// the caller retries next tick. upstream: `ExecuteAction(NOTH_PHASE_GROUND)`
    /// (`DoCastSpellIfCan(SPELL_TELEPORT_RETURN) == CAST_OK` gate).
    fn return_ground(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        let me = ctx.me();
        if !ctx.cast(me, SPELL_NOTH_TELEPORT_RETURN) {
            return false;
        }
        ctx.remove_aura(SPELL_IMMUNE_ALL);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.set_combat_script(false);
        self.on_balcony = false;
        self.summon_ms = 5_000;
        self.return_ms = None;
        // After cycles 1 and 2 he retreats again (110s / 180s); after the third he stays down.
        // Upstream writes these into the GROUND action it is about to disable, so its Noth never
        // leaves the floor again; this re-arms the balcony, as the three-phase switch intends.
        // UPSTREAM_BUGS.md (Noth never returns to his balcony).
        self.balcony_ms = match self.balcony_cycle {
            1 => Some(110_000),
            2 => Some(180_000),
            _ => None,
        };
        true
    }

    /// Summons one balcony wave, its make-up and cadence set by WHICH balcony this is: the first
    /// sends four Plagued Champions every 30 s; the second four Champions and two Guardians every
    /// 45 s; the third two Champions, two Constructs (in the NE and West corners) and two Guardians
    /// every 60 s. upstream: `ExecuteAction(NOTH_SUMMON)`'s `switch (m_phaseSub)` →
    /// `DoSummonPlaguedChampions(isThirdWave)` / `DoSummonPlaguedGuardians`.
    fn summon_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        let third_balcony = self.balcony_cycle >= 3;
        ctx.cast_triggered_untargeted(pick(&SPELL_CHAMP_SW));
        ctx.cast_triggered_untargeted(pick(&SPELL_CHAMP_NW));
        self.waves_alive += 2;
        if third_balcony {
            ctx.cast_triggered_untargeted(SPELL_CONSTRUCT_NE);
            ctx.cast_triggered_untargeted(SPELL_CONSTRUCT_WEST);
            self.waves_alive += 4; // constructs count double. upstream: `m_wavesNpcsCount += 2`.
        } else {
            ctx.cast_triggered_untargeted(pick(&SPELL_CHAMP_NE));
            ctx.cast_triggered_untargeted(pick(&SPELL_CHAMP_WEST));
            self.waves_alive += 2;
        }
        if self.balcony_cycle >= 2 {
            ctx.cast_triggered_untargeted(pick(&SPELL_GUARD_NENW));
            ctx.cast_triggered_untargeted(pick(&SPELL_GUARD_SW));
            self.waves_alive += 2;
        }
        // Re-arm: 30 s / 45 s / 60 s on balconies one / two / three.
        self.summon_ms = match self.balcony_cycle {
            1 => 30_000,
            2 => 45_000,
            _ => 60_000,
        };
        self.sub_wave += 1;
    }
}

impl CreatureScript for NothAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = NothAi::default();
        ctx.set_combat_script(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_NOTH, ENCOUNTER_IN_PROGRESS);
        let line = match urand(0, 2) {
            0 => SAY_NOTH_AGGRO_1,
            1 => SAY_NOTH_AGGRO_2,
            _ => SAY_NOTH_AGGRO_3,
        };
        ctx.broadcast_text(line, None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &NOTH_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_NOTH, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_NOTH_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Clear his Plagued adds on reset. upstream: EnterEvadeMode → SPELL_DESPAWN_SUMMONS.
        ctx.despawn_summons();
        // Reopen his entry door on a wipe. His door (GO 181200, startOpen=1) is sealed on the pull
        // and the latch reopens it on FAIL; without this the Plague wing stays walled off from
        // Heigan after every Noth wipe. upstream: boss_noth.cpp `boss_nothAI : BossAI` →
        // `EnterEvadeMode` → `SetData(TYPE_NOTH, FAIL)`.
        ctx.map_set_data(TYPE_NOTH, ENCOUNTER_FAIL);
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // Each blink his list casts wipes his threat. upstream: `OnSpellCast` (`spellBlinkSet` →
        // `DoResetThreat()`).
        if SPELL_NOTH_BLINKS.contains(&spell) {
            ctx.reset_threat();
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // His own leap striking him — the blink has landed him among the raid — Cripples them.
        // upstream: `SpellHit` (`caster == m_creature && Effect[EFFECT_INDEX_0] ==
        // SPELL_EFFECT_LEAP` → `DoCastSpellIfCan(nullptr, SPELL_CRIPPLE)`, untriggered). His four
        // blinks are the only effect-0 leaps he casts, so they stand for the effect check.
        if caster == ctx.me() && SPELL_NOTH_BLINKS.contains(&spell) {
            ctx.cast_with_flags(None, SPELL_CRIPPLE, 0);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Every add joins the fight. upstream: JustSummoned → SetInCombatWithZone.
        if let Some(victim) = ctx.victim() {
            ctx.start_attack(summon, victim);
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // When a balcony's adds are all cleared once its second wave is out, Noth comes down early.
        // upstream: SummonedCreatureJustDied (warriors excluded from the count;
        // `m_subWavesCount == 2`).
        if entry != NPC_PLAGUED_WARRIOR {
            self.waves_alive = self.waves_alive.saturating_sub(1);
            if self.waves_alive == 0 && self.sub_wave == 2 {
                self.return_ms = Some(100);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        if ctx.victim().is_none() {
            return;
        }
        // Each phase switch waits on its teleport: a failed cast holds the action ready for the next
        // tick. upstream: the actions `return` without `DisableCombatAction` unless `CAST_OK`.
        if let Some(remaining) = self.balcony_ms {
            if remaining <= diff {
                if !self.enter_balcony(ctx) {
                    self.balcony_ms = Some(0);
                }
            } else {
                self.balcony_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.return_ms {
            if remaining <= diff {
                if !self.return_ground(ctx) {
                    self.return_ms = Some(0);
                }
            } else {
                self.return_ms = Some(remaining - diff);
            }
        }
        if self.summon_ms <= diff {
            if self.on_balcony {
                self.summon_wave(ctx);
            } else {
                let me = ctx.me();
                ctx.cast(me, SPELL_SUMMON_SKELETONS);
                ctx.broadcast_text(SAY_NOTH_SUMMON, None);
                self.summon_ms = NOTH_GROUND_SUMMON_REPEAT_MS;
            }
        } else {
            self.summon_ms -= diff;
        }
    }
}

/// Summon Skeletons (29252) — its periodic trigger summons three Plagued Warriors at Noth each
/// few seconds, in place of a normal trigger spell.
///
/// upstream: `spell_summon_skeletons_noth`.
pub struct SummonSkeletonsNoth;

impl AuraScript for SummonSkeletonsNoth {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        for spell in SPELL_SUMMON_WARRIORS {
            ctx.cast_triggered_untargeted(spell);
        }
    }
}

// ── Maexxna ─────────────────────────────────────────────────────────────────────────────────────
// upstream: boss_maexxna.cpp (`boss_maexxna`).

/// Her encounter slot on the Naxxramas instance. `map_set_data(TYPE_MAEXXNA, ...)` routes to
/// [`InstanceNaxxramas::set_data`], which records the state and toggles her inner door
/// (`GO_ARAC_MAEX_INNER_DOOR`). upstream: `TYPE_MAEXXNA`.
const TYPE_MAEXXNA: u32 = 2;
/// Her permanent off-hand extra swing, self-applied on spawn. upstream: `SPELL_DOUBLE_ATTACK` (19818).
const SPELL_MAEXXNA_DOUBLE_ATTACK: u32 = 19_818;
/// The Spiderlings her list summons — each joins the fight. upstream: `NPC_SPIDERLING` (17055).
const NPC_MAEXXNA_SPIDERLING: u32 = 17_055;

/// upstream: `boss_maexxnaAI` (a `BossAI`). Her Web Spray / Poison Shock / Necrotic Poison / Web Wrap
/// / Summon Spiderling / Enrage rotation is the data-driven spell list; the script owns only the
/// spawn buff and sending each Spiderling into combat.
pub struct MaexxnaAi;

impl CreatureScript for MaexxnaAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Double Attack is a permanent self-buff, cast only while she lacks it. upstream: Reset →
        // `DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_MAEXXNA_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_MAEXXNA, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_MAEXXNA, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_MAEXXNA, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A summoned Spiderling charges into the raid. upstream: JustSummoned → SetInCombatWithZone.
        if entry == NPC_MAEXXNA_SPIDERLING
            && let Some(victim) = ctx.victim()
        {
            ctx.start_attack(summon, victim);
        }
    }
}

/// The six Web Wrap "message" spells Maexxna seeds on her victims (each target-38-resolves to a wall
/// anchor that reels the player in). upstream: the `targetSpells` list in `WebWrapMaexxna`.
const WEB_WRAP_MESSAGES: [u32; 6] = [29_280, 29_281, 29_282, 29_283, 29_285, 29_287];
/// How far across her chamber Maexxna seeds the wrap. upstream: the `ATTACKING_TARGET_ALL_SUITABLE` set.
const MAEXXNA_WEB_RANGE: f32 = 100.0;
/// The distance-banded pull spells the wall anchor casts to reel a player in (effect 124 + a stun).
/// upstream: `SPELL_WEB_WRAP_200/300/400/500` (28618-28621).
const SPELL_WEB_WRAP_BANDS: [(f32, u32); 4] = [
    (20.0, 28_618),
    (30.0, 28_619),
    (40.0, 28_620),
    (f32::MAX, 28_621),
];
/// The freeable Web Wrap NPC's (16486) lifecycle spells. upstream: `SPELL_WEB_WRAP_SUMMON` (28627),
/// `SPELL_SELF_STUN` (29826), `SPELL_CLEAR_WEB_WRAP_TARGET` (28628), `SPELL_CLEAR_WEB_WRAP_SELF`
/// (28629), `SPELL_WEBWRAP_STUN` (28622), `SPELL_KILL_WEBWRAP` (29108).
const SPELL_WEB_WRAP_SUMMON: u32 = 28_627;
const SPELL_WEB_WRAP_SELF_STUN: u32 = 29_826;
const SPELL_CLEAR_WEB_WRAP_TARGET: u32 = 28_628;
const SPELL_CLEAR_WEB_WRAP_SELF: u32 = 28_629;
const SPELL_WEBWRAP_STUN: u32 = 28_622;
const SPELL_KILL_WEBWRAP: u32 = 29_108;

/// Web Wrap (28673) — Maexxna seeds up to three non-tank raiders, each with a random message spell
/// that reels them to a wall. upstream: `WebWrapMaexxna`.
pub struct WebWrapMaexxna;

impl SpellScript for WebWrapMaexxna {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        use rand::seq::SliceRandom;
        let tank = ctx.victim();
        let mut players: Vec<ObjectGuid> = ctx
            .players_within_guids(MAEXXNA_WEB_RANGE)
            .into_iter()
            .filter(|&p| Some(p) != tank)
            .collect();
        let mut rng = rand::rng();
        players.shuffle(&mut rng);
        players.truncate(3);
        let mut messages = WEB_WRAP_MESSAGES;
        messages.shuffle(&mut rng);
        for (player, &message) in players.iter().zip(messages.iter()) {
            // Each victim casts a message spell; its target-38 resolves to a wall anchor.
            ctx.creature_cast_triggered_untargeted(*player, message);
        }
    }
}

/// A Web Wrap message (29280-29287) — resolved (target 38) onto a wall anchor, which reels the
/// casting player in with the distance-appropriate pull. upstream: `WebWrapMessage`.
pub struct WebWrapMessage;

impl SpellScript for WebWrapMessage {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // me = the wall anchor (target-38); caster = the wrapped player.
        let anchor = ctx.me();
        let (Some(at), Some(pt)) = (ctx.unit_position(anchor), ctx.unit_position(caster)) else {
            return;
        };
        let dist = (at.0 - pt.0).hypot(at.1 - pt.1);
        let wrap = SPELL_WEB_WRAP_BANDS
            .iter()
            .find(|&&(max, _)| dist <= max)
            .map_or(28_621, |&(_, spell)| spell);
        // The anchor reels the player in (effect 124 pull) and the wrap stun rider lands. upstream:
        // `unitTarget->CastSpell(caster, webWrapSpell)`.
        ctx.creature_cast_triggered(anchor, caster, wrap);
        // Spawn the freeable Web Wrap NPC on the player (raiders kill it to free them early). The
        // upstream invisible-man sync delays this until the player reaches the wall; collapsed here.
        ctx.creature_cast_triggered_untargeted(caster, SPELL_WEB_WRAP_SUMMON);
    }
}

/// The freeable Web Wrap NPC (16486) — summoned on a wrapped player; killing it frees them, and it
/// self-clears if the player dies first. upstream: `npc_web_wrapAI`.
#[derive(Default)]
pub struct WebWrapAi {
    check_ms: u32,
}

impl CreatureScript for WebWrapAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // It does not move; it holds itself in place. upstream: SetCombatMovement(false) + SELF_STUN.
        ctx.set_combat_movement(false);
        ctx.cast_triggered_at_self(SPELL_WEB_WRAP_SELF_STUN);
        self.check_ms = 1_000;
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Freed: strip the wrap polymorph + stun off the player who spawned it. upstream: JustDied →
        // CLEAR_WEB_WRAP_TARGET on the spawner.
        let me = ctx.me();
        if let Some(spawner) = ctx.summoner() {
            ctx.creature_cast_triggered(me, spawner, SPELL_CLEAR_WEB_WRAP_TARGET);
        }
        ctx.despawn_creature_after(me, 5_000);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // If the wrapped player died first, clear ourselves. upstream: the 1s victim-alive check.
        if self.check_ms <= diff {
            self.check_ms = 1_000;
            if ctx
                .summoner()
                .is_none_or(|spawner| ctx.unit_health(spawner) == 0)
            {
                ctx.cast_triggered_untargeted(SPELL_CLEAR_WEB_WRAP_SELF);
            }
        } else {
            self.check_ms -= diff;
        }
    }
}

/// Clear Web Wrap (28628 target / 28629 self) — frees the wrapped player or kills the spent web NPC.
/// upstream: `ClearWebWrap`.
pub struct ClearWebWrap {
    /// `true` for the self variant (28629 — the NPC kills itself); `false` for the target (28628).
    kill_self: bool,
}

impl ClearWebWrap {
    /// upstream: `SPELL_CLEAR_WEB_WRAP_TARGET` (28628) — strip the wrap off the freed player.
    #[must_use]
    pub fn target() -> Self {
        ClearWebWrap { kill_self: false }
    }

    /// upstream: `SPELL_CLEAR_WEB_WRAP_SELF` (28629) — the orphaned web NPC kills itself.
    #[must_use]
    pub fn web_npc() -> Self {
        ClearWebWrap { kill_self: true }
    }
}

impl SpellScript for ClearWebWrap {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        if self.kill_self {
            ctx.creature_cast_triggered_untargeted(target, SPELL_KILL_WEBWRAP);
        } else {
            ctx.creature_remove_aura(target, SPELL_WEB_WRAP_SUMMON);
            ctx.creature_remove_aura(target, SPELL_WEBWRAP_STUN);
        }
    }
}

// ── Gluth (boss_gluth) ──────────────────────────────────────────────────────────────────────────
// upstream: boss_gluth.cpp. The two-headed abomination of the construct wing: Mortal Wound on the
// tank, a periodic Frenzy and Terrifying Roar, the raid-wide Decimate (everyone — and his Zombie
// Chow — to 5% health), and a hard Berserk. That whole rotation is the data-driven spell list
// (1593201); the script never casts it itself (its combat actions for them are vestigial upstream —
// `ExecuteAction` handles only `GLUTH_CHOW_DELAY`). Decimate's two halves are its own scripts:
// [`Decimate`] floors each struck target and [`DecimateEvent`] (the spell's `SEND_EVENT` 10495)
// marches the chows onto him. His gimmick is the Zombie Chow: adds that shamble toward him and, if
// they reach him, are devoured to heal him 5% — so the raid must cut them down first (Decimate
// leaves them at 5%, easy to finish).

/// Gluth's encounter slot. upstream: `naxxramas.h` `TYPE_GLUTH`.
const TYPE_GLUTH: u32 = 11;
/// The Zombie Chow add. upstream: `NPC_ZOMBIE_CHOW`.
const NPC_ZOMBIE_CHOW: u32 = 16_360;

const EMOTE_GLUTH_ENRAGED: u32 = 2_384;
const EMOTE_DEVOURS_ZOMBIE_CHOW: u32 = 12_242;
const SPELL_GLUTH_DOUBLE_ATTACK: u32 = 19_818;
/// His list's tank debuff, fear and hard enrage — named for the tests that pin that the script
/// leaves them to the list. upstream: `SPELL_MORTALWOUND` / `SPELL_TERRIFYING_ROAR` /
/// `SPELL_BERSERK`.
#[cfg(test)]
const SPELL_MORTAL_WOUND: u32 = 25_646;
#[cfg(test)]
const SPELL_GLUTH_BERSERK: u32 = 26_662;
#[cfg(test)]
const SPELL_TERRIFYING_ROAR: u32 = 29_685;
/// His list's Frenzy: he emotes as it lands. upstream: `SPELL_FRENZY`.
const SPELL_GLUTH_FRENZY: u32 = 28_371;
/// Decimate — its script effect floors each struck raider and Zombie Chow at 5% health, and its
/// `SEND_EVENT` (10495) marches the chows onto Gluth. upstream: `SPELL_DECIMATE`.
#[cfg(test)]
const SPELL_DECIMATE: u32 = 28_374;
/// The custom-damage child Decimate deals each struck target. upstream: `SPELL_DECIMATE_DAMAGE`.
const SPELL_DECIMATE_DAMAGE: u32 = 28_375;
/// The Decimate event → Gluth: march every live Zombie Chow onto him.
const EVENT_GLUTH_DECIMATE: u32 = 1;

/// Decimate floors everyone at 5% of their maximum health. upstream: `Decimate`'s
/// `GetHealth() - GetMaxHealth() * 0.05f`.
const DECIMATE_FLOOR: f32 = 0.05;
/// Each devoured Zombie Chow heals Gluth this fraction of his pool. upstream: `ZombieChowSearchHeal`.
const ZOMBIE_CHOW_HEAL: f64 = 0.05;
/// How far Decimate / the chow round reaches across the chamber. upstream: the spell radii.
const GLUTH_ROOM_RANGE: f32 = 200.0;
/// The three chow conveyor spawn points (the `GLUTH_WORLD_TRIGGER_ZOMBIE_CHOW` World Triggers that
/// carry the 28216 summon aura while he fights — one chow each per 6 s tick). upstream: the trigger
/// spawns (coordinates per vmangos `aZombieSummonLoc`, the same trigger spots).
const GLUTH_CHOW_SPAWN_POINTS: [(f32, f32, f32); 3] = [
    (3_267.9, -3_172.1, 297.42),
    (3_253.2, -3_132.3, 297.42),
    (3_308.3, -3_185.8, 297.42),
];
/// The conveyor cadence — 28216 "Triggers 28217 every 6 secs". upstream: `SPELL_SUMMON_ZOMBIE_CHOW`.
const CHOW_SUMMON_MS: u32 = 6_000;
/// Zombie Chow Search cadence + reach — 28235 "Triggers 28236 every 3 secs", 28236's 15 yd radius.
/// upstream: `SPELL_ZOMBIE_CHOW_SEARCH`.
const CHOW_SEARCH_MS: u32 = 3_000;
const CHOW_SEARCH_RANGE: f32 = 15.0;
/// Call All Zombie Chow cadence + reach — 29681 triggers 29682 (radius index 14 = 8 yd), gluing
/// nearby chows to him. upstream: `SPELL_CALL_ALL_ZOMBIE_CHOW` / `CallAllZombies`.
const CHOW_CALL_MS: u32 = 3_000;
const CHOW_CALL_RANGE: f32 = 8.0;
/// From spotting a chow to devouring it. upstream: `ResetCombatAction(GLUTH_CHOW_DELAY, 1500)`.
const CHOW_DEVOUR_DELAY_MS: u32 = 1_500;

/// upstream: `boss_gluthAI`.
pub struct GluthAi {
    chow_summon_ms: u32,
    chow_search_ms: u32,
    chow_call_ms: u32,
    /// A spotted chow and the countdown to devouring it. upstream: `m_zombieChow` +
    /// `GLUTH_CHOW_DELAY`.
    devour: Option<(ObjectGuid, u32)>,
}

impl Default for GluthAi {
    fn default() -> Self {
        GluthAi {
            chow_summon_ms: CHOW_SUMMON_MS,
            chow_search_ms: CHOW_SEARCH_MS,
            chow_call_ms: CHOW_CALL_MS,
            devour: None,
        }
    }
}

impl GluthAi {
    /// Sends every live Zombie Chow marching on Gluth to be devoured: passive, out of its fight,
    /// walking to where he stands. upstream: `instance_naxxramas::DoHandleEvent`
    /// (`EVENT_ID_DECIMATE` — `SetReactState(REACT_PASSIVE)` + `AttackStop` + `DoResetThreat` +
    /// `MovePoint` at Gluth, over the instance's `m_zombieChowList`).
    fn march_chows(ctx: &mut ScriptCtx<'_>) {
        let (x, y, z, _) = ctx.position();
        for chow in ctx.creatures_near(NPC_ZOMBIE_CHOW, GLUTH_ROOM_RANGE) {
            if ctx.unit_alive(chow) {
                ctx.set_summon_react_state(chow, REACT_PASSIVE);
                ctx.stop_creature_combat(chow);
                ctx.move_creature_to(chow, x, y, z);
            }
        }
    }

    /// Devours one chow: kill it (the 28239 instakill) and heal himself 5% (the 28238 heal).
    /// upstream: `ZombieChowSingleTargetInstakill` + `ZombieChowSearchHeal`.
    fn devour_chow(ctx: &mut ScriptCtx<'_>, chow: ObjectGuid) {
        ctx.deal_damage(chow, ctx.unit_health(chow));
        let me = ctx.me();
        let max = ctx.creature_max_health(me);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a 5% fraction of a u32 health pool stays in range"
        )]
        let heal = (f64::from(max) * ZOMBIE_CHOW_HEAL).round() as u32;
        let healed = ctx.health().saturating_add(heal);
        ctx.set_creature_health(me, healed);
    }
}

impl CreatureScript for GluthAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = GluthAi::default();
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_GLUTH_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GLUTH, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GLUTH, ENCOUNTER_DONE);
        // The conveyor stops with him; the live chows are his summons and go down with the fight.
        // upstream: `JustDied` → `StopSummoning` (the trigger auras come off).
        ctx.despawn_summons();
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GLUTH, ENCOUNTER_FAIL);
        // upstream: `EnterEvadeMode` → `StopSummoning`; the outstanding chows (temp summons) fade.
        ctx.despawn_summons();
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // upstream: `OnSpellCast` — `if (spellInfo->Id == SPELL_FRENZY) DoBroadcastText(...)`.
        if spell == SPELL_GLUTH_FRENZY {
            ctx.broadcast_text(EMOTE_GLUTH_ENRAGED, None);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_GLUTH_DECIMATE {
            Self::march_chows(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }

        // The Zombie Chow conveyor — one chow per trigger point per 6 s, only while he fights.
        // upstream: the 28216 auras put on the three World Triggers on `Aggro` and stripped by
        // `StopSummoning` on evade/death.
        if self.chow_summon_ms <= diff {
            self.chow_summon_ms = CHOW_SUMMON_MS;
            for (x, y, z) in GLUTH_CHOW_SPAWN_POINTS {
                ctx.summon_at(
                    NPC_ZOMBIE_CHOW,
                    (x, y, z, 0.0),
                    TempSpawn::dead(),
                    None,
                    None,
                );
            }
        } else {
            self.chow_summon_ms -= diff;
        }
        // Zombie Chow Search — spot a chow in devour reach, emote, and eat it 1.5 s later.
        // upstream: 28236 → `AI_EVENT_CUSTOM_A` → `ReceiveAIEvent` (emote + the 1.5 s
        // `GLUTH_CHOW_DELAY`).
        if self.chow_search_ms <= diff {
            self.chow_search_ms = CHOW_SEARCH_MS;
            if self.devour.is_none()
                && let Some(chow) = ctx.nearest_creature(NPC_ZOMBIE_CHOW, CHOW_SEARCH_RANGE)
                && ctx.unit_alive(chow)
            {
                ctx.broadcast_text(EMOTE_DEVOURS_ZOMBIE_CHOW, Some(chow));
                self.devour = Some((chow, CHOW_DEVOUR_DELAY_MS));
            }
        } else {
            self.chow_search_ms -= diff;
        }
        // The armed devour: if the raid failed to kill the spotted chow in time, he eats it.
        // upstream: the `GLUTH_CHOW_DELAY` action (`!IsAlive` skips the meal).
        if let Some((chow, remaining)) = self.devour {
            if remaining <= diff {
                if ctx.unit_alive(chow) {
                    Self::devour_chow(ctx, chow);
                }
                self.devour = None;
            } else {
                self.devour = Some((chow, remaining - diff));
            }
        }
        // Call All Zombie Chow — chows already at his feet stay glued to him instead of chasing.
        // upstream: 29682's `MoveFollow(caster, radius)` over its 8 yd radius.
        if self.chow_call_ms <= diff {
            self.chow_call_ms = CHOW_CALL_MS;
            let (x, y, z, _) = ctx.position();
            for chow in ctx.creatures_near(NPC_ZOMBIE_CHOW, CHOW_CALL_RANGE) {
                if ctx.unit_alive(chow) {
                    ctx.move_creature_to(chow, x, y, z);
                }
            }
        } else {
            self.chow_call_ms -= diff;
        }
    }
}

/// Decimate (28374) — its script effect floors each struck raider, player-controlled unit and Zombie
/// Chow at 5% of its maximum health through the 28375 custom-damage child; every other creature is
/// spared. (The 7 s "decimates all nearby flesh" emote and 28404 devour are the event's
/// `dbscripts_on_event` rows; the chow march is [`DecimateEvent`].) upstream: `boss_gluth.cpp`
/// `Decimate::OnEffectExecute` (`EFFECT_INDEX_0`).
pub struct Decimate;

impl SpellScript for Decimate {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        // "Return if not player, pet nor Zombie Chow NPC".
        if !ctx.is_player_controlled(target) && ctx.unit_entry(target) != NPC_ZOMBIE_CHOW {
            return;
        }
        let health = ctx.unit_health(target);
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "upstream's `int32 damage = GetHealth() - GetMaxHealth() * 0.05f` float math"
        )]
        let damage = (health as f32 - ctx.unit_max_health(target) as f32 * DECIMATE_FLOOR) as i32;
        if damage > 0 {
            ctx.cast_custom_triggered(caster, target, SPELL_DECIMATE_DAMAGE, damage);
        }
    }
}

/// Decimate's `SEND_EVENT` (10495): Gluth, its caster and the event's source, sends every live
/// Zombie Chow marching onto himself. The event's `dbscripts_on_event` rows still run after it.
/// upstream: `ProcessEventId_naxxramas` → `instance_naxxramas::DoHandleEvent(EVENT_ID_DECIMATE)`
/// (returning `false` with Gluth found, so the DB event script runs too). The instance's chow
/// bookkeeping lives on Gluth's AI here, so the event is relayed to him.
pub struct DecimateEvent;

impl EventScript for DecimateEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let gluth = ctx.source();
        if gluth.entry() == NPC_GLUTH_BOSS {
            ctx.notify(gluth, EVENT_GLUTH_DECIMATE);
        }
    }
}

/// A Zombie Chow: a combat add that fights the raid from spawn — the devour pressure is Gluth's own
/// search/call auras (and the Decimate march), not a scripted death-walk. upstream:
/// `instance_naxxramas::OnCreatureRespawn` (`NPC_ZOMBIE_CHOW` → `SetInCombatWithZone`) +
/// `OnCreatureDeath` (corpse `ForcedDespawn(2000)`).
#[derive(Default)]
pub struct ZombieChowAi;

impl CreatureScript for ZombieChowAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // It joins the fight the moment it shambles off the conveyor. upstream:
        // `OnCreatureRespawn` → `SetInCombatWithZone`.
        ctx.set_in_combat_with_zone();
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // The corpse fades quickly. upstream: `OnCreatureDeath` → `ForcedDespawn(2000)`.
        ctx.despawn_after(2_000);
    }
}

// ── Instructor Razuvious (boss_razuvious) ───────────────────────────────────────────────────────
// upstream: boss_razuvious.cpp. The Death Knight wing's drill instructor. His Unbalancing Strike /
// Disrupting Shout rotation is the data-driven spell list; the script owns his lines, his
// disappointment when a mind-controlled Understudy taunts him (Disrupting Shout's `SPELL_TAUNT`), the
// triumphant shout when Disrupting Shout silences a caster, and Hopeless on death. (The Obedience
// Crystal / Understudy possess is its own actor — Razuvious himself only reacts to the taunt.)

/// Razuvious's encounter slot. upstream: `naxxramas.h` `TYPE_RAZUVIOUS`.
const TYPE_RAZUVIOUS: u32 = 6;

/// His four aggro lines + slay/death. upstream: `SAY_AGGRO1..4` / `SAY_SLAY` / `SAY_DEATH`.
const SAY_RAZ_AGGRO: [u32; 4] = [13_075, 13_076, 13_078, 13_080];
const SAY_RAZ_SLAY: u32 = 13_081;
/// upstream: `boss_razuvious.cpp` `AddOnKillText(SAY_SLAY)`.
const RAZ_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_RAZ_SLAY)];
const SAY_RAZ_DEATH: u32 = 13_079;
/// His disappointed retorts when an Understudy taunts him. upstream: `SAY_UNDERSTUDY_TAUNT_1..4`.
const SAY_UNDERSTUDY_TAUNT: [u32; 4] = [13_077, 13_072, 13_073, 13_074];
const EMOTE_TRIUMPHANT_SHOUT: u32 = 13_082;

/// The Understudy's taunt, Disrupting Shout, and the wipe-wide Hopeless. upstream: `SPELL_TAUNT` /
/// `SPELL_DISRUPTING_SHOUT` / `SPELL_HOPELESS`.
const SPELL_DK_TAUNT: u32 = 29_060;
const SPELL_DISRUPTING_SHOUT: u32 = 29_107;
const SPELL_HOPELESS: u32 = 29_125;

/// upstream: `boss_razuviousAI`.
#[derive(Default)]
pub struct RazuviousAi {
    /// Whether this Disrupting Shout cast already drew the triumphant shout. upstream: `m_oneHit`.
    one_hit: bool,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl CreatureScript for RazuviousAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: `BossAI::Reset` → `CombatAI::Reset` (`m_onKillCooldown = false`).
        *self = RazuviousAi::default();
    }

    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_RAZUVIOUS, ENCOUNTER_IN_PROGRESS);
        ctx.broadcast_text(pick(&SAY_RAZ_AGGRO), None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &RAZ_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_RAZUVIOUS, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_RAZ_DEATH, None);
        // The Hopeless debuff washes over the raid as he falls. upstream: `SPELL_HOPELESS`.
        ctx.cast_triggered_untargeted(SPELL_HOPELESS);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_RAZUVIOUS, ENCOUNTER_FAIL);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // A possessed Understudy taunted him — he scoffs. upstream: `SpellHit(SPELL_TAUNT)`.
        if spell == SPELL_DK_TAUNT {
            ctx.broadcast_text(pick(&SAY_UNDERSTUDY_TAUNT), None);
        }
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // The triumphant shout when Disrupting Shout silences a caster (once per cast). upstream:
        // `SpellHitTarget(SPELL_DISRUPTING_SHOUT)` (the mana-power check stands in as "a player hit").
        if spell == SPELL_DISRUPTING_SHOUT && target.is_player() && !self.one_hit {
            ctx.broadcast_text(EMOTE_TRIUMPHANT_SHOUT, None);
            self.one_hit = true;
        }
    }

    fn on_spell_cast(&mut self, _ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        if spell == SPELL_DISRUPTING_SHOUT {
            self.one_hit = false;
        }
    }
}

// ── Sapphiron (boss_sapphiron) ──────────────────────────────────────────────────────────────────
// upstream: boss_sapphiron.cpp. The frost wyrm of the frostwyrm lair. His ground phase is his
// SPELLSET_GROUND spell list (1598901: Cleave, Tail Sweep, Life Drain, Blizzard) — the script never
// casts those itself. Every 46 s while above 10% health he flies to his lift-off point, calls his
// Wing Buffet, hovers and swaps to SPELLSET_AIR (1598902), whose Icebolt (28526, [`IceBolt`])
// encases a random raider every 3 s. The icebolt that finds five already cast starts the 7-second
// Frost Breath (cast time kept), empties his list (SPELLSET_NULL) and arms the landing 10 s out; he
// is back on the ground set 2 s after touching down. Berserk at fifteen minutes. The Blizzard his
// ground list calls down ([`SummonBlizzard`]) chases a random raider.
//
// The shelter is upstream's, not an approximation: each Icebolt (28522) carries a one-second
// periodic-trigger aura whose script — `PeriodicIceBolt` — grants the encased raider frost immunity
// (31800) AND summons the physical Ice Block gameobject (28535 → GO 181247). The block's model
// occludes line of sight from the map's dynamic collision tree, and Frost Breath (28524) gathers its
// targets through `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, which is line-of-sight filtered — so the
// un-encased raid survives by standing in a block's shadow.

/// Sapphiron's encounter slot. upstream: `naxxramas.h` `TYPE_SAPPHIRON`.
const TYPE_SAPPHIRON: u32 = 13;
/// His Blizzard add. upstream: `NPC_BLIZZARD`.
const NPC_BLIZZARD: u32 = 16_474;
/// Where he is summoned, in his frozen pit. upstream: `sapphironPositions`.
const SAPPHIRON_SPAWN: (f32, f32, f32, f32) = (3521.48, -5234.87, 137.626, 4.533_29);
/// The birth-animation duration before he materialises. upstream: the `m_sapphironSpawnTimer = 22000`.
const SAPPHIRON_SPAWN_DELAY_MS: u32 = 22_000;

const EMOTE_BREATH: u32 = 7_213;
const EMOTE_SAPPH_ENRAGED: u32 = 2_384;
/// The one-shot animations of his take-off and touch-down. upstream: `EMOTE_ONESHOT_LIFTOFF` /
/// `EMOTE_ONESHOT_LAND` (SharedDefines.h).
const EMOTE_ONESHOT_LIFTOFF: u32 = 254;
const EMOTE_ONESHOT_LAND: u32 = 293;
const SPELL_SAPPH_DOUBLE_ATTACK: u32 = 19_818;
const SPELL_FROST_AURA: u32 = 28_529;
const SPELL_SAPPH_BERSERK: u32 = 26_662;
/// His ground list's four abilities — named for the tests that pin that the script leaves them to
/// the list. upstream: `SPELL_CLEAVE` / `SPELL_TAIL_SWEEP` / `SPELL_LIFE_DRAIN` /
/// `SPELL_SUMMON_BLIZZARD_INIT`.
#[cfg(test)]
const SPELL_SAPPH_CLEAVE: u32 = 19_983;
#[cfg(test)]
const SPELL_TAIL_SWEEP: u32 = 15_847;
#[cfg(test)]
const SPELL_LIFE_DRAIN: u32 = 28_542;
#[cfg(test)]
const SPELL_SUMMON_BLIZZARD_INIT: u32 = 28_560;
/// The Blizzard (16474) summon the struck raider casts. upstream: `SPELL_SUMMON_BLIZZARD`.
const SPELL_SUMMON_BLIZZARD: u32 = 28_561;
/// His air list's Icebolt, whose script effect drives the air phase. upstream: `SPELL_ICEBOLT_INIT`.
#[cfg(test)]
const SPELL_ICEBOLT_INIT: u32 = 28_526;
/// The ice encasement, the frost immunity it grants, the physical ice block it raises, and the great
/// Frost Breath. upstream: `SPELL_ICEBOLT` (28522) + `SPELL_ICEBOLT_IMMUNITY` (31800) +
/// `SPELL_ICEBLOCK_SUMMON` (28535) + `SPELL_FROST_BREATH` (28524).
const SPELL_ICEBOLT: u32 = 28_522;
const SPELL_ICEBOLT_IMMUNITY: u32 = 31_800;
/// `SPELL_EFFECT_SUMMON_OBJECT_WILD` (76) with `EffectMiscValue[0] = 181247` — the "Ice Block"
/// gameobject the encased raider is entombed in. Its display (6752, `World\Goober\G_IceBlock.mdx`)
/// carries collision geometry, so the block occludes line of sight from the map's dynamic tree — and
/// THAT is how the un-encased raid survives Frost Breath. upstream: `SPELL_ICEBLOCK_SUMMON`.
const SPELL_ICEBLOCK_SUMMON: u32 = 28_535;
const SPELL_FROST_BREATH: u32 = 28_524;
/// The breath's visual dummy, fired as the breath starts. upstream: `SPELL_FROST_BREATH_DUMMY`.
const SPELL_FROST_BREATH_DUMMY: u32 = 30_101;
/// `SPELL_EFFECT_ACTIVATE_OBJECT` (86) carrying `GameObjectActions::DESPAWN` (15) at
/// `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER` (40), with a `spell_script_target` row naming GO 181247 —
/// so the thawed raider who casts it tears down the ONE Ice Block nearest him, his own.
/// upstream: `SPELL_DESPAWN_ICEBLOCK_GO`.
const SPELL_DESPAWN_ICEBLOCK_GO: u32 = 28_523;
const SPELL_DRAGON_HOVER: u32 = 18_430;
/// The Wing Buffet (17025) he calls up at take-off, and the aura whose tick despawns it 20 s later
/// through Despawn Buffet. upstream: `SPELL_SUMMON_WING_BUFFET` / `SPELL_DESPAWN_WING_BUFFET` /
/// `SPELL_DESPAWN_BUFFET_EFFECT`.
const SPELL_SUMMON_WING_BUFFET: u32 = 29_329;
const SPELL_DESPAWN_WING_BUFFET: u32 = 29_330;
const SPELL_DESPAWN_BUFFET_EFFECT: u32 = 29_336;
/// His three spell lists. upstream: `SPELLSET_GROUND` / `SPELLSET_AIR` / `SPELLSET_NULL`.
const SPELLSET_SAPPH_GROUND: u32 = 1_598_901;
const SPELLSET_SAPPH_AIR: u32 = 1_598_902;
const SPELLSET_SAPPH_NULL: u32 = 1_598_903;
/// Where he flies to take off, and the point id his arrival reports. upstream: `aLiftOffPosition` +
/// `MovePoint(1, …)`.
const SAPPH_LIFT_OFF_POSITION: (f32, f32, f32) = (3522.386, -5236.784, 137.709);
const SAPPH_LIFT_OFF_POINT: u32 = 1;

/// He lifts off every 46 s while above 10% health. upstream: the `SAPPHIRON_AIR_PHASE` action.
const SAPPH_AIR_INTERVAL_MS: u32 = 46_000;
/// He stays grounded below this health. upstream: the `GetHealthPercent() > 10.f` gate.
const SAPPH_AIR_MIN_PCT: f32 = 0.10;
/// The icebolt that finds this many already cast also starts the breath — the sixth. upstream:
/// `IceBolt`'s `if (boss_ai->m_iceboltCount >= 5u)`.
const SAPPH_ICEBOLTS_BEFORE_BREATH: u32 = 5;
/// From the breath starting to touching down, then to the ground fight resuming. upstream:
/// `ResetCombatAction(SAPPHIRON_LANDING_PHASE, 10s)` + `ResetTimer(SAPPHIRON_GROUND_PHASE, 2s)`.
const SAPPH_LANDING_MS: u32 = 10_000;
const SAPPH_GROUND_MS: u32 = 2_000;
const SAPPH_BERSERK_MS: u32 = 15 * 60 * 1_000;
/// [`IceBolt`] → Sapphiron: his air list's icebolt went off.
const EVENT_SAPPH_ICEBOLT: u32 = 1;

/// Which half of the fight Sapphiron is in. upstream: `PHASE_GROUND` / `PHASE_LIFT_OFF`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SapphironPhase {
    Ground,
    LiftOff,
}

/// upstream: `boss_sapphironAI`.
pub struct SapphironAi {
    phase: SapphironPhase,
    /// Countdown to the next take-off (`None` while airborne). upstream: `SAPPHIRON_AIR_PHASE`.
    air_ms: Option<u32>,
    /// Countdown to the hard enrage (`None` once cast). upstream: `SAPPHIRON_BERSERK`.
    berserk_ms: Option<u32>,
    /// Icebolts cast this air phase. upstream: `m_iceboltCount`.
    icebolt_count: u32,
    /// Countdown to touching down, armed by the breath. upstream: `SAPPHIRON_LANDING_PHASE`.
    landing_ms: Option<u32>,
    /// Countdown from touching down to the ground fight. upstream: `SAPPHIRON_GROUND_PHASE`.
    ground_ms: Option<u32>,
}

impl Default for SapphironAi {
    fn default() -> Self {
        SapphironAi {
            phase: SapphironPhase::Ground,
            air_ms: Some(SAPPH_AIR_INTERVAL_MS),
            berserk_ms: Some(SAPPH_BERSERK_MS),
            icebolt_count: 0,
            landing_ms: None,
            ground_ms: None,
        }
    }
}

impl SapphironAi {
    /// Sets off for the lift-off point: death-proof, his melee and chase dropped, his cast cut
    /// short. The take-off itself happens on arrival ([`on_movement_inform`]). upstream:
    /// `ExecuteAction(SAPPHIRON_AIR_PHASE)`.
    ///
    /// [`on_movement_inform`]: CreatureScript::on_movement_inform
    fn lift_off(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = SapphironPhase::LiftOff;
        self.air_ms = None;
        ctx.set_death_prevention(true);
        ctx.interrupt_non_melee_spells();
        ctx.set_combat_movement(false);
        ctx.set_melee_enabled(false);
        let (x, y, z) = SAPPH_LIFT_OFF_POSITION;
        ctx.move_to_point(x, y, z, SAPPH_LIFT_OFF_POINT);
    }

    /// One air-list Icebolt: encase a random raider not already encased, and on the sixth start the
    /// Frost Breath — its 7 s cast time kept — empty his list and arm the landing. upstream:
    /// `IceBolt::OnEffectExecute`.
    fn icebolt(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        // upstream: `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 0, SPELL_ICEBOLT,
        // SELECT_FLAG_PLAYER | SELECT_FLAG_NOT_AURA)` → `CastSpell(target, SPELL_ICEBOLT,
        // TRIGGERED_NONE)`. The immunity and the physical ice block are NOT cast from here: 28522's
        // own periodic-trigger aura raises them (see `PeriodicIceBolt`).
        if let Some(target) = ctx.random_player_attacker_without_aura(SPELL_ICEBOLT) {
            ctx.creature_cast(me, target, SPELL_ICEBOLT);
        }
        if self.icebolt_count >= SAPPH_ICEBOLTS_BEFORE_BREATH {
            // upstream: `CastSpell(nullptr, SPELL_FROST_BREATH_DUMMY, TRIGGERED_IGNORE_COOLDOWNS |
            // TRIGGERED_IGNORE_CURRENT_CASTED_SPELL | TRIGGERED_IGNORE_GCD)`, then
            // `CastSpell(nullptr, SPELL_FROST_BREATH, TRIGGERED_IGNORE_COOLDOWNS |
            // TRIGGERED_IGNORE_GCD)` — untriggered, so the breath keeps its cast bar.
            ctx.cast_with_partial_trigger_flags(
                me,
                None,
                SPELL_FROST_BREATH_DUMMY,
                partial_trigger_flag::IGNORE_COOLDOWNS
                    | partial_trigger_flag::IGNORE_CURRENT_CASTED_SPELL
                    | partial_trigger_flag::IGNORE_GCD,
            );
            ctx.cast_with_partial_trigger_flags(
                me,
                None,
                SPELL_FROST_BREATH,
                partial_trigger_flag::IGNORE_COOLDOWNS | partial_trigger_flag::IGNORE_GCD,
            );
            ctx.broadcast_text(EMOTE_BREATH, None);
            ctx.set_spell_list(SPELLSET_SAPPH_NULL);
            self.landing_ms = Some(SAPPH_LANDING_MS);
        }
        self.icebolt_count += 1;
    }

    /// Back on the ground set, melee and chase restored (re-enabling combat movement resumes the
    /// chase), and the next take-off armed. upstream: `HandleGroundPhase`.
    fn ground_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = SapphironPhase::Ground;
        let me = ctx.me();
        ctx.set_spell_list(SPELLSET_SAPPH_GROUND);
        ctx.set_death_prevention(false);
        ctx.set_combat_movement(true);
        ctx.set_melee_enabled(true);
        ctx.creature_remove_aura(me, SPELL_DRAGON_HOVER);
        ctx.set_summon_hover(me, false);
        self.air_ms = Some(SAPPH_AIR_INTERVAL_MS);
    }
}

impl CreatureScript for SapphironAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = SapphironAi::default();
        let me = ctx.me();
        ctx.set_combat_movement(true);
        ctx.set_death_prevention(false);
        ctx.set_melee_enabled(true);
        ctx.set_summon_hover(me, false);
        // Back on his template list (the ground set) — a wipe mid-air leaves it on the air or empty
        // set. upstream: `BossAI::Reset` → `SetSpellList(GetCreatureInfo()->SpellList)`.
        ctx.set_spell_list(SPELLSET_SAPPH_GROUND);
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_SAPPH_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_SAPPHIRON, ENCOUNTER_IN_PROGRESS);
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_FROST_AURA, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_FROST_AURA,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_SAPPHIRON, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_SAPPHIRON, ENCOUNTER_FAIL);
    }

    fn just_prevented_death(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Untouchable while airborne — the clamp to 1 HP just holds. upstream: the air-phase
        // `SetDeathPrevention(true)`.
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, _point_id: u32) {
        // The take-off proper, at the lift-off point. upstream: `MovementInform` (`POINT_MOTION_TYPE`
        // while `PHASE_LIFT_OFF`).
        if move_type != POINT_MOTION_TYPE || self.phase != SapphironPhase::LiftOff {
            return;
        }
        let me = ctx.me();
        // The Wing Buffet, and the aura that despawns it. upstream: `if (DoCastSpellIfCan(m_creature,
        // SPELL_SUMMON_WING_BUFFET) == CAST_OK) DoCastSpellIfCan(m_creature,
        // SPELL_DESPAWN_WING_BUFFET)`.
        if ctx.cast(me, SPELL_SUMMON_WING_BUFFET) {
            ctx.cast(me, SPELL_DESPAWN_WING_BUFFET);
        }
        ctx.emote(EMOTE_ONESHOT_LIFTOFF);
        ctx.set_summon_hover(me, true);
        ctx.cast_triggered_untargeted(SPELL_DRAGON_HOVER);
        self.icebolt_count = 0;
        ctx.set_spell_list(SPELLSET_SAPPH_AIR);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_SAPPH_ICEBOLT {
            self.icebolt(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Berserk at fifteen minutes (either phase). upstream: `SAPPHIRON_BERSERK`.
        if let Some(remaining) = self.berserk_ms {
            if remaining <= diff {
                if ctx.cast(me, SPELL_SAPPH_BERSERK) {
                    ctx.broadcast_text(EMOTE_SAPPH_ENRAGED, None);
                    self.berserk_ms = None;
                }
            } else {
                self.berserk_ms = Some(remaining - diff);
            }
        }
        // The landing: touch down, then fight on the ground 2 s later (the ground timer is ticked
        // first, so the touch-down's own tick does not eat into it). upstream:
        // `HandleLandingPhase` → `HandleGroundPhase`.
        if tick_once(&mut self.ground_ms, diff) {
            self.ground_phase(ctx);
        }
        if tick_once(&mut self.landing_ms, diff) {
            ctx.emote(EMOTE_ONESHOT_LAND);
            self.ground_ms = Some(SAPPH_GROUND_MS);
        }
        // Take off every 46 s while healthy enough; the action retries until he is. upstream:
        // `SAPPHIRON_AIR_PHASE` (re-armed by `GetSubsequentActionTimer` only through
        // `HandleGroundPhase`).
        if let Some(remaining) = self.air_ms {
            if remaining > diff {
                self.air_ms = Some(remaining - diff);
            } else if ctx.health_pct() > SAPPH_AIR_MIN_PCT {
                self.lift_off(ctx);
            } else {
                self.air_ms = Some(0);
            }
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // The Blizzard chases a random raider. upstream: `JustSummoned(NPC_BLIZZARD)` →
        // `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 0, nullptr, SELECT_FLAG_PLAYER)`.
        if entry == NPC_BLIZZARD
            && let Some(target) = ctx.random_player_attacker()
        {
            ctx.start_attack(summon, target);
        }
    }
}

/// Icebolt (28526) — his air list's every-3-s cast, whose script effect drives the whole air phase:
/// it hands the turn to his AI ([`SapphironAi`]), which encases a raider and, on the sixth, breathes.
/// upstream: `IceBolt` (`spell_sapphiron_icebolt`, bound to 28526) — its `OnEffectExecute` reaches
/// into `boss_sapphironAI` through a `dynamic_cast`, the AI-to-AI call a notify stands in for here.
pub struct IceBolt;

impl SpellScript for IceBolt {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.notify(caster, EVENT_SAPPH_ICEBOLT);
    }
}

/// Summon Blizzard (28560) — the struck raider calls the Blizzard (28561 → NPC 16474) down on
/// himself on Sapphiron's behalf, so it is Sapphiron's AI that sends it after a random raider.
/// upstream: `SummonBlizzard` (`spell_sapphiron_blizzard`) —
/// `unitTarget->CastSpell(unitTarget, SPELL_SUMMON_BLIZZARD, TRIGGERED_OLD_TRIGGERED, nullptr,
/// nullptr, spell->GetCaster()->GetObjectGuid())`.
pub struct SummonBlizzard;

impl SpellScript for SummonBlizzard {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        ctx.creature_cast_triggered_for_at_self(target, SPELL_SUMMON_BLIZZARD, caster);
    }
}

/// Sapphiron's Wing Buffet Despawn (29330) — its periodic tick (no trigger spell of its own) casts
/// Despawn Buffet, which finds the Wing Buffet he called up at take-off. upstream:
/// `SapphironsWingBuffetDespawn` (`spell_sapphiron_despawn_buffet`) — `data.spellInfo =
/// SPELL_DESPAWN_BUFFET_EFFECT`.
pub struct SapphironsWingBuffetDespawn;

impl AuraScript for SapphironsWingBuffetDespawn {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.cast_triggered_at_self(SPELL_DESPAWN_BUFFET_EFFECT);
    }
}

/// Despawn Buffet (29336) — the Wing Buffet it reaches vanishes. upstream: `DespawnBuffet`
/// (`spell_despawn_buffet`) — `ForcedDespawn()` on a creature target.
pub struct DespawnBuffet;

impl SpellScript for DespawnBuffet {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        if !target.is_player() {
            ctx.despawn_creature_after(target, 0);
        }
    }
}

/// Icebolt (28522) — the encasement aura. Each of its one-second periodic ticks replaces the
/// (absent) trigger spell with the pair that entombs the raider: frost immunity 31800, then the
/// physical Ice Block 28535 raises GO 181247 beside him. Both are gated on the immunity not being up
/// yet, so exactly one block goes up per encasement and the remaining twenty-four ticks are no-ops.
///
/// The block is what shelters everyone else: its display model (6752,
/// `World\Goober\G_IceBlock.mdx`) carries collision geometry, so once the gameobject enters the
/// map it occludes line of sight, and Frost Breath's `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` gather
/// is line-of-sight filtered.
///
/// upstream: `PeriodicIceBolt` (`spell_sapphiron_icebolt_aura`, bound to 28522 by
/// `spell_scripts`) — `data.spellInfo = sSpellTemplate.LookupEntry(SPELL_ICEBLOCK_SUMMON)` is how it
/// swaps the tick's trigger, which this port expresses as the script casting it directly (the engine
/// suppresses the default trigger whenever an `AuraScript` is bound).
pub struct PeriodicIceBolt;

impl AuraScript for PeriodicIceBolt {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let me = ctx.me();
        if !ctx.unit_alive(me) || ctx.unit_has_aura(me, SPELL_ICEBOLT_IMMUNITY) {
            return;
        }
        ctx.cast_triggered_at_self(SPELL_ICEBOLT_IMMUNITY);
        ctx.cast_triggered_at_self(SPELL_ICEBLOCK_SUMMON);
    }
}

/// Despawn Ice Block (30132) — the thaw. Frost Breath's third effect triggers this on the way out,
/// and its `SPELL_EFFECT_SCRIPT_EFFECT` half gathers every enemy around the breath's source
/// (`TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, which is line-of-sight filtered from that same
/// source). Each PLAYER it reaches is released: the frost immunity 31800 and the Icebolt 28522 both
/// come off, and he casts 28523 to tear his own Ice Block down.
///
/// Without this the blocks stood for 28535's full duration long after the breath that was supposed
/// to shatter them, sheltering the raid from the next one too.
///
/// The other half of 30132 — its `SPELL_EFFECT_ACTIVATE_OBJECT` slot at
/// `TARGET_ENUM_GAMEOBJECTS_SCRIPT_AOE_AT_SRC_LOC` — has no `spell_script_target` rows in the
/// content DB (nor in CMaNGOS's own dump), so upstream resolves no object for it and it does
/// nothing. 28523, cast per released player here, is what actually removes the blocks.
///
/// upstream: `DespawnIceBlock` (`spell_sapphiron_iceblock`, bound to 30132 by `spell_scripts`)
pub struct DespawnIceBlock;

impl SpellScript for DespawnIceBlock {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let me = ctx.me();
        // upstream: `if (unitTarget->GetTypeId() == TYPEID_PLAYER)` — only raiders thaw.
        if !me.is_player() {
            return;
        }
        ctx.creature_remove_aura(me, SPELL_ICEBOLT_IMMUNITY);
        ctx.creature_remove_aura(me, SPELL_ICEBOLT);
        ctx.cast_triggered_untargeted(SPELL_DESPAWN_ICEBLOCK_GO);
    }
}

/// `go_sapphiron_birth` (GO 181356): lighting the frozen blood begins Sapphiron's birth. The first
/// use (his encounter idle) flips the slot to `SPECIAL`, which starts the instance's 22 s summon
/// timer and lets the object play its hatching animation; later uses do nothing. upstream:
/// `GOUse_go_sapphiron_birth`.
pub struct SapphironBirth;

impl GoUseScript for SapphironBirth {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_SAPPHIRON) != ENCOUNTER_NOT_STARTED {
            return true; // already summoned (or fought): leave the object inert.
        }
        // SPECIAL drives the spawn timer in the instance update; `false` lets the GO animate.
        ctx.map_set_data(TYPE_SAPPHIRON, ENCOUNTER_SPECIAL);
        false
    }
}

// ── Thaddius + Stalagg + Feugen (boss_thaddius) ─────────────────────────────────────────────────
// upstream: boss_thaddius.cpp. The construct wing's finale. The two tesla-coil adds Stalagg and
// Feugen must die within ten seconds of each other: each feigns death when killed and its twin
// stands it back up after ten seconds — unless the twin is also down, in which case the overloading
// teslas jolt the dormant Thaddius awake. He then hurls Ball/Chain Lightning and berserks. (His and
// the adds' rotations are the data-driven spell list upstream; the Polarity Shift charge subsystem
// and the Magnetic Pull tank-swap — both needing new spell-targeting hooks — land separately.)

/// `UNIT_FIELD_FLAGS` bits that park the dormant Thaddius and the feigning adds. upstream: Unit.h.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// Stand states. upstream: Unit.h `UNIT_STAND_STATE_STAND` / `_DEAD`.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_DEAD: u8 = 7;

// Stalagg / Feugen lines. upstream: `SAY_STAL_*` / `SAY_FEUG_*`.
const SAY_STAL_AGGRO: u32 = 13_083;
const SAY_STAL_SLAY: u32 = 13_085;
const SAY_STAL_DEATH: u32 = 13_084;
const SAY_FEUG_AGGRO: u32 = 13_023;
const SAY_FEUG_SLAY: u32 = 13_025;
const SAY_FEUG_DEATH: u32 = 13_024;
// Thaddius lines. upstream: `SAY_AGGRO_1..3` / `SAY_SLAY` / `SAY_DEATH` / `EMOTE_TESLA_OVERLOAD`.
const SAY_THADDIUS_AGGRO: [u32; 3] = [13_086, 13_087, 13_088];
const SAY_THADDIUS_SLAY: u32 = 13_096;
/// upstream: `boss_thaddius.cpp` `AddOnKillText(SAY_SLAY)` / `(SAY_STAL_SLAY)` / `(SAY_FEUG_SLAY)`.
const THADDIUS_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_THADDIUS_SLAY)];
const STALAGG_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_STAL_SLAY)];
const FEUGEN_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_FEUG_SLAY)];
const SAY_THADDIUS_DEATH: u32 = 13_089;
const EMOTE_TESLA_OVERLOAD: u32 = 12_178;

// Thaddius spells. upstream: the `boss_thaddius` spell enum.
const SPELL_THADDIUS_SPAWN: u32 = 28_160; // the dormant-stun aura that holds him until the teslas pop
// His list's (1592801) rotation and the adds' (1592901 / 1593001) — named for the tests that pin
// that the scripts leave them to the lists. upstream: `SPELL_BALL_LIGHTNING` /
// `SPELL_CHAIN_LIGHTNING` / `SPELL_BESERK`, `SPELL_WARSTOMP` / `SPELL_STATIC_FIELD` /
// `SPELL_POWERSURGE`.
#[cfg(test)]
const SPELL_BALL_LIGHTNING: u32 = 28_299;
#[cfg(test)]
const SPELL_CHAIN_LIGHTNING: u32 = 28_167;
#[cfg(test)]
const SPELL_THADDIUS_BERSERK: u32 = 27_680;
#[cfg(test)]
const SPELL_WARSTOMP: u32 = 28_125;
#[cfg(test)]
const SPELL_STATIC_FIELD: u32 = 28_135;
#[cfg(test)]
const SPELL_POWERSURGE: u32 = 28_134;
/// The actual Magnetic Pull displacement (effect 124, pull-towards). upstream: spell 28337 — the
/// pull the Magnetic Pull A/B (28338/28339) script relay ultimately fires onto each add's tank.
const SPELL_MAGNETIC_PULL: u32 = 28_337;
/// Stalagg's list's Magnetic Pull A (script-targeting Feugen) and the B half Feugen answers it with
/// (script-targeting Stalagg). upstream: `SPELL_MAGNETIC_PULL_A` / `SPELL_MAGNETIC_PULL_B`.
const SPELL_MAGNETIC_PULL_A: u32 = 28_338;
const SPELL_MAGNETIC_PULL_B: u32 = 28_339;

// Polarity Shift. upstream: the `boss_thaddius` charge enum.
/// The dummy area effect that recharges the raid — its per-target assignment is the `PolarityShift`
/// script; his list casts it.
#[cfg(test)]
const SPELL_POLARITY_SHIFT: u32 = 28_089;
/// The two charges (the periodic-trigger auras) and their stacking damage buffs. upstream:
/// `SPELL_POSITIVE_CHARGE` (28059) / `SPELL_NEGATIVE_CHARGE` (28084) + the `_BUFF` pair.
const SPELL_POSITIVE_CHARGE: u32 = 28_059;
const SPELL_NEGATIVE_CHARGE: u32 = 28_084;
const SPELL_POSITIVE_CHARGE_BUFF: u32 = 29_659;
const SPELL_NEGATIVE_CHARGE_BUFF: u32 = 29_660;
/// The friendly-area charge damage each charge periodically pulses. upstream:
/// `SPELL_POSITIVE_CHARGE_DAMAGE` (28062) / `SPELL_NEGATIVE_CHARGE_DAMAGE` (28085).
const SPELL_POSITIVE_CHARGE_DAMAGE: u32 = 28_062;
const SPELL_NEGATIVE_CHARGE_DAMAGE: u32 = 28_085;
/// The radius within which same-charge raiders amplify each other (and the charge pulse reaches).
/// upstream: the hardcoded 13 yd in `ThaddiusCharge::OnPeriodicTrigger`.
const CHARGE_RANGE: f32 = 13.0;

// Cross-actor notify events.
const EVENT_THADDIUS_ACTIVATE: u32 = 1; // an add → Thaddius: the teslas overload, wake up
const EVENT_THADDIUS_RESET: u32 = 2; // the instance → an add: the fight wiped, stand back up
const EVENT_ADD_FAKED: u32 = 3; // an add → its twin: I have just feigned death
const EVENT_ADD_REVIVED: u32 = 4; // an add → its twin: I am back up

/// The ten-second window the raid must kill both adds within. upstream: `ResetTimer(REVIVE, 10s)`.
const ADD_REVIVE_MS: u32 = 10_000;
/// The delay from both adds going down to the teslas overloading Thaddius. upstream: the
/// `THADDIUS_ADD_SHOCK_OVERLOAD` 14s action.
const ADD_SHOCK_OVERLOAD_MS: u32 = 14_000;
/// The brief immobilize after a revive before the add re-chases. upstream: `PauseCombatMovement`.
const ADD_REVIVE_PAUSE_MS: u32 = 1_500;

/// upstream: `boss_thaddiusAI`. His Polarity Shift / Chain Lightning / Ball Lightning / Berserk
/// rotation is his spell list (1592801) — upstream gives him no combat action at all.
#[derive(Default)]
pub struct ThaddiusAi {
    /// `false` while dormant (stunned, immune); set once the teslas overload him awake.
    active: bool,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl ThaddiusAi {
    /// Park him dormant — suspended, unselectable, immune, stun-visual up. upstream: `Reset`.
    fn go_dormant(ctx: &mut ScriptCtx<'_>) {
        ctx.set_combat_script(true);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_THADIUS_SPAWN, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_THADDIUS_SPAWN,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }
}

impl CreatureScript for ThaddiusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        let was_active = self.active;
        *self = ThaddiusAi::default();
        Self::go_dormant(ctx);
        // A wipe after he woke: hand the wing back so the instance stands the twins up.
        if was_active {
            ctx.map_set_data(TYPE_THADDIUS, ENCOUNTER_FAIL);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The overloading teslas jolt him awake. upstream: Shock → remove SPELL_THADIUS_SPAWN.
        if event == EVENT_THADDIUS_ACTIVATE && !self.active {
            self.active = true;
            ctx.remove_aura(SPELL_THADDIUS_SPAWN);
            ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.set_combat_script(false);
            ctx.broadcast_text(pick(&SAY_THADDIUS_AGGRO), None);
            ctx.set_in_combat_with_zone();
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &THADDIUS_ON_KILL);
    }

    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_THADDIUS, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_THADDIUS_DEATH, None);
        // Clear the twins as he falls. upstream: `JustDied` → ForcedDespawn of Feugen & Stalagg.
        for entry in [NPC_STALAGG, NPC_FEUGEN] {
            if let Some(add) = ctx.map_select_guid(entry) {
                ctx.despawn_creature_after(add, 0);
            }
        }
    }
}

/// Which tesla-coil add this is. upstream: the `NPC_STALAGG` / `NPC_FEUGEN` branch in
/// `boss_thaddiusAddsAI`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThaddiusAdd {
    Stalagg,
    Feugen,
}

impl ThaddiusAdd {
    fn twin_entry(self) -> u32 {
        match self {
            ThaddiusAdd::Stalagg => NPC_FEUGEN,
            ThaddiusAdd::Feugen => NPC_STALAGG,
        }
    }

    fn aggro_text(self) -> u32 {
        match self {
            ThaddiusAdd::Stalagg => SAY_STAL_AGGRO,
            ThaddiusAdd::Feugen => SAY_FEUG_AGGRO,
        }
    }

    fn on_kill(self) -> &'static [KillReaction] {
        match self {
            ThaddiusAdd::Stalagg => &STALAGG_ON_KILL,
            ThaddiusAdd::Feugen => &FEUGEN_ON_KILL,
        }
    }

    fn death_text(self) -> u32 {
        match self {
            ThaddiusAdd::Stalagg => SAY_STAL_DEATH,
            ThaddiusAdd::Feugen => SAY_FEUG_DEATH,
        }
    }
}

/// The shared Stalagg/Feugen state. upstream: `boss_thaddiusAddsAI` (the superclass driving both).
struct AddCommon {
    which: ThaddiusAdd,
    /// `true` while feigning death after a killing blow. upstream: `m_isFakingDeath`.
    faking: bool,
    /// `true` once the twin reports it too is down. upstream: the twin's `IsCountingDead`.
    twin_down: bool,
    /// Counting down to the revive check, once feigning. upstream: `THADDIUS_ADD_REVIVE`.
    revive_ms: Option<u32>,
    /// Counting down to the tesla overload, once both are down. upstream: `THADDIUS_ADD_SHOCK_OVERLOAD`.
    shock_ms: Option<u32>,
    /// The post-revive movement hold before it re-chases. upstream: `THADDIUS_ADD_HOLD`.
    pause_ms: Option<u32>,
    /// upstream: `AddOnKillText(SAY_STAL_SLAY)` / `(SAY_FEUG_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl AddCommon {
    fn new(which: ThaddiusAdd) -> Self {
        AddCommon {
            which,
            faking: false,
            twin_down: false,
            revive_ms: None,
            shock_ms: None,
            pause_ms: None,
            on_kill: OnKillReactions::default(),
        }
    }

    /// Stand fresh — full health, upright, attackable, fighting. upstream: `Reset` / `Revive`.
    fn stand_fresh(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.faking = false;
        self.twin_down = false;
        self.revive_ms = None;
        self.shock_ms = None;
        self.pause_ms = None;
        // `Revive` chains through `Reset` → `BossAI::Reset` → `CombatAI::Reset`, which clears it.
        self.on_kill = OnKillReactions::default();
        let me = ctx.me();
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        let max = ctx.creature_max_health(me);
        ctx.set_creature_health(me, max);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_death_prevention(true);
        ctx.set_combat_script(false);
        ctx.set_combat_movement(true);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.map_set_data(TYPE_THADDIUS, ENCOUNTER_IN_PROGRESS);
        ctx.broadcast_text(self.which.aggro_text(), None);
        // Pulling one drags in the twin. upstream: `Aggro` → otherAdd->AI()->AttackStart.
        if let Some(twin) = ctx.map_select_guid(self.which.twin_entry()) {
            ctx.start_attack(twin, who);
        }
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The killing blow was clamped to 1 HP — feign death and wait for the twin. upstream:
        // `JustPreventedDeath`. (Guarded so repeated blows on the feigning add do not re-arm it.)
        if self.faking {
            return;
        }
        self.faking = true;
        let me = ctx.me();
        ctx.set_creature_health(me, 1);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_stand_state(STAND_STATE_DEAD);
        ctx.set_combat_script(true);
        ctx.move_idle();
        ctx.broadcast_text(self.which.death_text(), None);
        if let Some(twin) = ctx.map_select_guid(self.which.twin_entry()) {
            ctx.notify(twin, EVENT_ADD_FAKED);
        }
        self.revive_ms = Some(ADD_REVIVE_MS);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, event: u32) {
        match event {
            EVENT_ADD_FAKED => self.twin_down = true,
            EVENT_ADD_REVIVED => self.twin_down = false,
            EVENT_THADDIUS_RESET => self.stand_fresh(ctx),
            _ => {}
        }
    }

    /// Stalagg answers his list's Magnetic Pull A by having Feugen cast the B half, so both tanks
    /// swap across. upstream: `boss_stalaggAI::OnSpellCast` (`SPELL_MAGNETIC_PULL_A` →
    /// `feugen->CastSpell(nullptr, SPELL_MAGNETIC_PULL_B, TRIGGERED_OLD_TRIGGERED)`).
    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32) {
        if self.which == ThaddiusAdd::Stalagg
            && spell == SPELL_MAGNETIC_PULL_A
            && let Some(feugen) = ctx.map_select_guid(NPC_FEUGEN)
        {
            ctx.creature_cast_triggered_untargeted(feugen, SPELL_MAGNETIC_PULL_B);
        }
    }

    /// Stand the twin back up, rejoining the fight after a brief hold. upstream: `Revive`.
    fn revive(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.reset_threat();
        self.stand_fresh(ctx);
        ctx.set_combat_movement(false);
        self.pause_ms = Some(ADD_REVIVE_PAUSE_MS);
        if let Some(twin) = ctx.map_select_guid(self.which.twin_entry()) {
            ctx.notify(twin, EVENT_ADD_REVIVED);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The revive check: stand back up, or — if both are down — overload the teslas.
        if let Some(rem) = self.revive_ms {
            if rem <= diff {
                self.revive_ms = None;
                if self.twin_down {
                    self.shock_ms = Some(ADD_SHOCK_OVERLOAD_MS);
                } else {
                    self.revive(ctx);
                }
            } else {
                self.revive_ms = Some(rem - diff);
            }
        }
        // The tesla overload that wakes Thaddius. upstream: SHOCK_OVERLOAD → Trigger Teslas → Shock.
        if let Some(rem) = self.shock_ms {
            if rem <= diff {
                self.shock_ms = None;
                let me = ctx.me();
                ctx.broadcast_text(EMOTE_TESLA_OVERLOAD, Some(me));
                if let Some(thaddius) = ctx.map_select_guid(NPC_THADDIUS) {
                    ctx.notify(thaddius, EVENT_THADDIUS_ACTIVATE);
                }
            } else {
                self.shock_ms = Some(rem - diff);
            }
        }
        // Re-chase after the brief post-revive hold.
        if let Some(rem) = self.pause_ms {
            if rem <= diff {
                self.pause_ms = None;
                ctx.set_combat_movement(true);
            } else {
                self.pause_ms = Some(rem - diff);
            }
        }
        // Their War Stomp / Power Surge / Static Field / Magnetic Pull rotation is their spell
        // lists' (1592901 / 1593001): upstream gives the adds no combat action.
    }
}

/// Stalagg / Feugen — Thaddius's two tesla-coil adds, sharing [`AddCommon`]; the variant is fixed at
/// construction (`boss_stalagg` / `boss_feugen`). upstream: `boss_stalaggAI` / `boss_feugenAI`.
pub struct ThaddiusAddAi(AddCommon);

impl ThaddiusAddAi {
    /// upstream: `boss_stalaggAI`.
    #[must_use]
    pub fn stalagg() -> Self {
        ThaddiusAddAi(AddCommon::new(ThaddiusAdd::Stalagg))
    }

    /// upstream: `boss_feugenAI`.
    #[must_use]
    pub fn feugen() -> Self {
        ThaddiusAddAi(AddCommon::new(ThaddiusAdd::Feugen))
    }
}

impl CreatureScript for ThaddiusAddAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.0.stand_fresh(ctx);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        self.0.aggro(ctx, who);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        let pool = self.0.which.on_kill();
        self.0.on_kill.killed_unit(ctx, victim, pool);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_THADDIUS, ENCOUNTER_FAIL);
        self.0.stand_fresh(ctx);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.0.just_prevented_death(ctx);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        self.0.on_notify(ctx, event);
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        self.0.on_spell_cast(ctx, spell);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.0.update(ctx, diff);
    }
}

/// Magnetic Pull A (28338, Stalagg → Feugen) / B (28339, Feugen → Stalagg) — the struck add casts
/// the real pull (28337) onto the CASTER's victim, dragging the caster's tank across to itself.
/// upstream: `MagneticPullThaddius` (`spell_magnetic_pull_thaddius`) —
/// `target->CastSpell(caster->GetVictim(), 28337, TRIGGERED_OLD_TRIGGERED)`.
pub struct MagneticPullThaddius;

impl SpellScript for MagneticPullThaddius {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        if let Some(victim) = ctx.creature_victim(caster) {
            ctx.creature_cast_triggered(target, victim, SPELL_MAGNETIC_PULL);
        }
    }
}

/// The beam a tesla coil holds its add with, the bolt it fires once the add is dragged away, and
/// how far the add may stray. upstream: `SPELL_STALAGG_CHAIN` (28096) / `SPELL_FEUGEN_CHAIN`
/// (28111), `Shock` (28099), and `FeugenStalaggTeslaEffect`'s `IsWithinDistInMap(unitTarget, 60.0f)`.
const SPELL_STALAGG_CHAIN: u32 = 28_096;
const SPELL_FEUGEN_CHAIN: u32 = 28_111;
const SPELL_TESLA_SHOCK: u32 = 28_099;
const TESLA_CHAIN_RANGE: f32 = 60.0;

/// Stalagg / Feugen Tesla Effect (28098 / 28110) — each Tesla Coil's one-second passive tick strikes
/// its add. While the add stays within 60 yd the coil (rooted, immune to the raid) chains it; drag
/// the add further and the coil drops the chain, turns attackable, and Shocks a random unit off its
/// threat list every tick. upstream: `FeugenStalaggTeslaEffect`
/// (`spell_feugen_stalagg_tesla_effect`), whose chain spell is picked by the effect's spell id —
/// bound per id here, each carrying its chain.
pub struct FeugenStalaggTeslaEffect {
    chain: u32,
}

impl FeugenStalaggTeslaEffect {
    /// Stalagg Tesla Effect (28098) → Stalagg Chain (28096).
    #[must_use]
    pub fn stalagg() -> Self {
        FeugenStalaggTeslaEffect {
            chain: SPELL_STALAGG_CHAIN,
        }
    }

    /// Feugen Tesla Effect (28110) → Feugen Chain (28111).
    #[must_use]
    pub fn feugen() -> Self {
        FeugenStalaggTeslaEffect {
            chain: SPELL_FEUGEN_CHAIN,
        }
    }
}

impl SpellScript for FeugenStalaggTeslaEffect {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, coil: ObjectGuid) {
        let add = ctx.me();
        if add.is_player() || !ctx.unit_alive(add) {
            return;
        }
        // "This state is found in sniffs and is probably caused by another aura like 23973 but as
        // we are not sure (the aura does not show up in sniffs), we handle the state here".
        ctx.root_creature(coil);
        let in_range = ctx.within_dist(coil, TESLA_CHAIN_RANGE);
        if in_range && !ctx.unit_has_aura(add, self.chain) {
            ctx.set_unit_flag_on(coil, UNIT_FLAG_IMMUNE_TO_PLAYER, true);
            ctx.creature_cast_triggered(coil, add, self.chain);
        } else if !in_range {
            // "Not in range and fight in progress: remove aura and cast Shock onto players".
            ctx.remove_unit_aura(add, self.chain);
            ctx.set_unit_flag_on(coil, UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            if let Some(target) = ctx.random_attacker_of(coil) {
                ctx.creature_cast(coil, target, SPELL_TESLA_SHOCK);
            }
        }
    }
}

/// Polarity Shift (28089) — the dummy area effect recharges every struck raider: the first two it
/// strikes take opposite charges, every later one a random charge. upstream: `boss_thaddius.cpp`
/// `PolarityShift::OnEffectExecute` (`spell->GetScriptValue()` / `SetScriptValue`).
pub struct PolarityShift;

impl SpellScript for PolarityShift {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        // Wipe any prior charge + its damage buff, then assign a fresh charge. upstream: remove both
        // charges then cast the new one.
        for spell in [
            SPELL_POSITIVE_CHARGE,
            SPELL_NEGATIVE_CHARGE,
            SPELL_POSITIVE_CHARGE_BUFF,
            SPELL_NEGATIVE_CHARGE_BUFF,
        ] {
            ctx.creature_remove_aura(target, spell);
        }
        // The cast's script value alternates the first two raiders it strikes: the first takes a
        // random charge (and the value remembers it), the second the opposite one (and the value
        // turns to 1), every later raider a random one.
        let random = || {
            if urand(0, 1) == 0 {
                SPELL_POSITIVE_CHARGE
            } else {
                SPELL_NEGATIVE_CHARGE
            }
        };
        let charge = match ctx.cast_value() {
            0 => {
                let charge = random();
                ctx.set_cast_value(u64::from(charge));
                charge
            }
            value if value == u64::from(SPELL_POSITIVE_CHARGE) => {
                ctx.set_cast_value(1);
                SPELL_NEGATIVE_CHARGE
            }
            value if value == u64::from(SPELL_NEGATIVE_CHARGE) => {
                ctx.set_cast_value(1);
                SPELL_POSITIVE_CHARGE
            }
            _ => random(),
        };
        ctx.creature_cast_triggered_at_self(target, charge);
    }
}

/// A Positive/Negative Charge (28059 / 28084) — the periodic-trigger aura a raider carries. Each
/// tick it re-stacks its damage buff to the count of same-charge raiders clustered nearby, then
/// pulses its charge damage (a friendly-area pulse the [`ThaddiusChargeDamage`] filter narrows to opposite
/// charges). upstream: `ThaddiusCharge` (the buff side) + the DBC periodic that fires the damage.
pub struct ThaddiusCharge {
    charge: u32,
    buff: u32,
    damage: u32,
}

impl ThaddiusCharge {
    /// upstream: the positive-charge binding (28059).
    #[must_use]
    pub fn positive() -> Self {
        ThaddiusCharge {
            charge: SPELL_POSITIVE_CHARGE,
            buff: SPELL_POSITIVE_CHARGE_BUFF,
            damage: SPELL_POSITIVE_CHARGE_DAMAGE,
        }
    }

    /// upstream: the negative-charge binding (28084).
    #[must_use]
    pub fn negative() -> Self {
        ThaddiusCharge {
            charge: SPELL_NEGATIVE_CHARGE,
            buff: SPELL_NEGATIVE_CHARGE_BUFF,
            damage: SPELL_NEGATIVE_CHARGE_DAMAGE,
        }
    }
}

impl AuraScript for ThaddiusCharge {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // A fresh charge clears whatever damage buff a prior charge left. upstream: `OnApply`.
        let holder = ctx.me();
        ctx.creature_remove_aura(holder, SPELL_POSITIVE_CHARGE_BUFF);
        ctx.creature_remove_aura(holder, SPELL_NEGATIVE_CHARGE_BUFF);
    }

    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let holder = ctx.me();
        // Re-stack the damage buff to the number of same-charge raiders clustered nearby — the
        // tighter the cluster, the harder the pulse. upstream: the same-charge count.
        let nearby = ctx.players_within_guids(CHARGE_RANGE);
        let same = nearby
            .iter()
            .filter(|&&p| p != holder && ctx.unit_has_aura(p, self.charge))
            .count();
        ctx.creature_remove_aura(holder, self.buff);
        for _ in 0..same {
            ctx.creature_cast_triggered_at_self(holder, self.buff);
        }
        // Then pulse the charge damage onto fellow raiders, naming no unit. upstream: the DBC
        // periodic trigger, whose `Aura::CastTriggeredSpell` names the holder — and the pulse
        // (28062 / 28085) carries `SPELL_ATTR_EX_EXCLUDE_CASTER`, so `CheckCast` refuses it at its
        // own holder and it never goes off. Fixed here: `UPSTREAM_BUGS.md` (Thaddius's polarity
        // charges never pulse their damage).
        ctx.creature_cast_triggered_untargeted(holder, self.damage);
    }
}

/// The Positive/Negative Charge damage (28062 / 28085) — a friendly-area pulse that spares raiders
/// sharing its charge. upstream: `ThaddiusChargeDamage::OnCheckTarget`.
pub struct ThaddiusChargeDamage {
    /// The charge whose holders are immune to this pulse (same polarity).
    same_charge: u32,
}

impl ThaddiusChargeDamage {
    /// upstream: the positive-charge damage binding (28062 — spares positive-charge raiders).
    #[must_use]
    pub fn positive() -> Self {
        ThaddiusChargeDamage {
            same_charge: SPELL_POSITIVE_CHARGE,
        }
    }

    /// upstream: the negative-charge damage binding (28085 — spares negative-charge raiders).
    #[must_use]
    pub fn negative() -> Self {
        ThaddiusChargeDamage {
            same_charge: SPELL_NEGATIVE_CHARGE,
        }
    }
}

impl SpellScript for ThaddiusChargeDamage {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        // Only opposite charges take the pulse. upstream: `OnCheckTarget` rejecting same-charge.
        !ctx.has_aura(self.same_charge)
    }
}

// ── The Four Horsemen (boss_four_horsemen) ──────────────────────────────────────────────────────
// upstream: boss_four_horsemen.cpp. The military wing's finale — Lady Blaumeux, Highlord Mograine,
// Thane Korthazz, and Sir Zeliek, each on the shared [`HorsemanAi`]. Each periodically Marks every
// raider near it; the Mark stacks and its damage escalates per stack ([`HorsemenMark`]), so the raid
// rotates the four corners to keep any one Mark low. The Mark and the signature ability (Void Zone /
// Righteous Fire / Meteor / Holy Wrath) are each Horseman's spell list (1606x01) — the script never
// casts them; at twenty minutes it swaps to the enrage list (1606x02, Marks every second). The script
// owns Shield Wall at 50% / 20%, a flavour taunt, and the Spirit each leaves on death.

/// Which Horseman this is. upstream: the four `boss_*AI` classes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Horseman {
    Blaumeux,
    Mograine,
    Korthazz,
    Zeliek,
}

impl Horseman {
    /// His template spell list (Mark + signature + Berserk); the enrage list is the next id.
    /// upstream: `GetCreatureInfo()->SpellList` (`creature_template.spelllist`).
    fn spell_list(self) -> u32 {
        match self {
            Horseman::Blaumeux => 1_606_501,
            Horseman::Mograine => 1_606_201,
            Horseman::Korthazz => 1_606_401,
            Horseman::Zeliek => 1_606_301,
        }
    }

    /// The Mark this Horseman stacks on the raid — his list's. upstream: `markSpellList`.
    #[cfg(test)]
    fn mark(self) -> u32 {
        match self {
            Horseman::Blaumeux => 28_833,
            Horseman::Mograine => 28_834,
            Horseman::Korthazz => 28_832,
            Horseman::Zeliek => 28_835,
        }
    }

    /// The signature ability — his list's. upstream: Void Zone / Righteous Fire / Meteor / Holy
    /// Wrath.
    #[cfg(test)]
    fn signature(self) -> u32 {
        match self {
            Horseman::Blaumeux => 28_863,
            Horseman::Mograine => 28_882,
            Horseman::Korthazz => 28_884,
            Horseman::Zeliek => 28_883,
        }
    }

    /// The Spirit left on death. upstream: `spiritSpellList`.
    fn spirit(self) -> u32 {
        match self {
            Horseman::Blaumeux => 28_931,
            Horseman::Mograine => 28_928,
            Horseman::Korthazz => 28_932,
            Horseman::Zeliek => 28_934,
        }
    }

    /// Aggro lines (Mograine has three; the rest one). upstream: `AddOnAggroText`.
    fn aggro_texts(self) -> &'static [u32] {
        match self {
            Horseman::Blaumeux => &[13_010],
            Horseman::Mograine => &[13_051, 13_052, 13_053],
            Horseman::Korthazz => &[13_034],
            Horseman::Zeliek => &[13_097],
        }
    }

    /// Slay lines (Mograine has two; the rest one). upstream: `AddOnKillText`.
    fn on_kill(self) -> &'static [KillReaction] {
        match self {
            Horseman::Blaumeux => &[KillReaction::Text(13_012)],
            Horseman::Mograine => &[KillReaction::Text(13_055), KillReaction::Text(13_056)],
            Horseman::Korthazz => &[KillReaction::Text(13_036)],
            Horseman::Zeliek => &[KillReaction::Text(13_099)],
        }
    }

    fn death_text(self) -> u32 {
        match self {
            Horseman::Blaumeux => 13_011,
            Horseman::Mograine => 13_054,
            Horseman::Korthazz => 13_035,
            Horseman::Zeliek => 13_098,
        }
    }

    /// The flavour taunt. upstream: `SAY_*_SPECIAL`.
    fn special_text(self) -> u32 {
        match self {
            Horseman::Blaumeux => 13_013,
            Horseman::Mograine => 13_057,
            Horseman::Korthazz => 13_037,
            Horseman::Zeliek => 13_100,
        }
    }
}

/// Shield Wall — the 76%-damage-reduction self-buff at 50% and 20% health. upstream: `SPELL_SHIELDWALL`.
const SPELL_HORSEMEN_SHIELDWALL: u32 = 29_061;
/// The 20-minute enrage. upstream: the `*_ENRAGE` 20min action that swaps to the harder spell list.
const HORSEMEN_ENRAGE_MS: u32 = 20 * 60 * 1_000;

/// upstream: the four `boss_*AI` classes (one shared body; the variant is fixed at construction).
pub struct HorsemanAi {
    which: Horseman,
    special_ms: u32,
    /// Countdown to the enrage list (`None` once swapped). upstream: `*_ENRAGE`.
    enrage_ms: Option<u32>,
    shield_50: bool,
    shield_20: bool,
    /// upstream: `AddOnKillText(SAY_*_SLAY…)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl HorsemanAi {
    fn new(which: Horseman) -> Self {
        HorsemanAi {
            which,
            special_ms: urand(5_000, 120_000),
            enrage_ms: Some(HORSEMEN_ENRAGE_MS),
            shield_50: false,
            shield_20: false,
            on_kill: OnKillReactions::default(),
        }
    }

    /// upstream: `boss_lady_blaumeuxAI`.
    #[must_use]
    pub fn blaumeux() -> Self {
        HorsemanAi::new(Horseman::Blaumeux)
    }

    /// upstream: `boss_alexandros_mograineAI`.
    #[must_use]
    pub fn mograine() -> Self {
        HorsemanAi::new(Horseman::Mograine)
    }

    /// upstream: `boss_thane_korthazzAI`.
    #[must_use]
    pub fn korthazz() -> Self {
        HorsemanAi::new(Horseman::Korthazz)
    }

    /// upstream: `boss_sir_zeliekAI`.
    #[must_use]
    pub fn zeliek() -> Self {
        HorsemanAi::new(Horseman::Zeliek)
    }
}

/// The Four Horsemen's entrance line: a horseman past any of these three corners (east of `x`
/// AND south of `y`) is out of his room and resets. upstream: `boss_four_horsemen.cpp`
/// `resetCoords`.
const HORSEMEN_RESET_COORDS: [(f32, f32); 3] = [
    (2_577.3, -3_024.0),
    (2_585.9, -3_015.1),
    (2_594.6, -3_006.7),
];

impl CreatureScript for HorsemanAi {
    fn leashing_check(&self, _respawn: (f32, f32, f32), x: f32, y: f32, _z: f32) -> Option<bool> {
        // upstream: each horseman's constructor `SetLeashingCheck` (the same three quadrants).
        Some(
            HORSEMEN_RESET_COORDS
                .iter()
                .any(|&(line_x, line_y)| x > line_x && y < line_y),
        )
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = HorsemanAi::new(self.which);
        // Back on his template list after a wipe past the enrage. upstream: `Reset` →
        // `SetSpellList(GetCreatureInfo()->SpellList)`.
        ctx.set_spell_list(self.which.spell_list());
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_IN_PROGRESS);
        ctx.broadcast_text(pick(self.which.aggro_texts()), None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, self.which.on_kill());
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // The instance tallies the four kills; the wing door opens only on the fourth.
        ctx.map_set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);
        ctx.broadcast_text(self.which.death_text(), None);
        // He leaves his Spirit behind. upstream: `JustDied` → SPELL_SPIRIT_*.
        ctx.cast_triggered_untargeted(self.which.spirit());
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        if ctx.victim().is_none() {
            return;
        }
        // Shield Wall — once each as he crosses 50% then 20% health; an untriggered cast refused
        // (he is mid-cast) is retried on the next tick. upstream: the timerless actions
        // (`if (DoCastSpellIfCan(nullptr, SPELL_SHIELDWALL) == CAST_OK) DisableCombatAction`),
        // which carry no health check and so both fire at the pull; the thresholds their names
        // (and the pre-rework `m_healthPercentageCheck` 50 → 20) give are restored here — see
        // UPSTREAM_BUGS.md (The Four Horsemen raise both Shield Walls at the pull).
        if !self.shield_50 && ctx.health_pct() <= 0.50 {
            if ctx.cast_with_flags(None, SPELL_HORSEMEN_SHIELDWALL, 0) {
                self.shield_50 = true;
            }
        } else if !self.shield_20
            && ctx.health_pct() <= 0.20
            && ctx.cast_with_flags(None, SPELL_HORSEMEN_SHIELDWALL, 0)
        {
            self.shield_20 = true;
        }
        // The flavour taunt. upstream: `*_SPECIAL`.
        if self.special_ms <= diff {
            ctx.broadcast_text(self.which.special_text(), None);
            self.special_ms = urand(5_000, 120_000);
        } else {
            self.special_ms -= diff;
        }
        // The 20-minute enrage: the enrage list, whose Marks come every second. upstream: `*_ENRAGE`
        // → `SetSpellList(GetCreatureInfo()->SpellList + 1)`. Sir Zeliek's upstream action ids are
        // crossed, so his enrage list arrives with his first taunt (5-120 s in) and his twenty-minute
        // action only taunts; he enrages at twenty minutes like the other three here — see
        // UPSTREAM_BUGS.md (Sir Zeliek enrages with his first taunt).
        if let Some(remaining) = self.enrage_ms {
            if remaining <= diff {
                self.enrage_ms = None;
                ctx.set_spell_list(self.which.spell_list() + 1);
            } else {
                self.enrage_ms = Some(remaining - diff);
            }
        }
    }
}

/// A Mark of Blaumeux/Mograine/Korthazz/Zeliek (28833/28834/28832/28835) — each application escalates
/// its damage by the holder's current stack. upstream: `HorsemenMark::OnApply`.
pub struct HorsemenMark {
    mark: u32,
}

impl HorsemenMark {
    /// upstream: the binding for one Horseman's Mark.
    #[must_use]
    pub fn for_spell(mark: u32) -> Self {
        HorsemenMark { mark }
    }
}

impl AuraScript for HorsemenMark {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // Escalating damage by stack: 1→0, 2→250, 3→1000, 4→3000, then 1000 per stack. upstream:
        // `OnApply` casting 28836 with the stack-scaled custom damage.
        let holder = ctx.me();
        let damage = match ctx.aura_stack_count(self.mark) {
            0 | 1 => return,
            2 => 250,
            3 => 1_000,
            4 => 3_000,
            n => 1_000 * n,
        };
        ctx.deal_damage(holder, damage);
    }
}

// ── Gothik the Harvester (boss_gothik) — the AI phase spine ─────────────────────────────────────
// upstream: boss_gothik.cpp. The military wing's gatekeeper. He opens with a four-line speech, then
// holds the balcony (unattackable) summoning waves of undead onto the living (right) side while the
// raid splits across a central gate; at four and a half minutes he teleports to the ground, ferries
// between the two sides every twenty seconds flinging Shadow Bolts, and after four teleports (or
// below 30% health) throws open the central gate so both sides merge — every live add on either
// side is flung across it (the Spectral/Unrelenting Side Assault casts from the instance plus his
// own cross-side threat seeding). The spectral-transfer anchor relay is [`GothikRelay`].

const SAY_GOTHIK_SPEECH: [u32; 4] = [13_030, 13_031, 13_032, 13_033];
const SAY_GOTHIK_KILL: u32 = 13_027;
/// upstream: `boss_gothik.cpp` `AddOnKillText(SAY_KILL)`.
const GOTHIK_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_GOTHIK_KILL)];
const SAY_GOTHIK_DEATH: u32 = 13_026;
const SAY_GOTHIK_TELEPORT: u32 = 13_028;

/// His ground-phase teleports between the living (right) and spectral (left) sides. upstream:
/// `SPELL_TELEPORT_RIGHT` (28025) / `SPELL_TELEPORT_LEFT` (28026).
const SPELL_GOTHIK_TELEPORT_RIGHT: u32 = 28_025;
const SPELL_GOTHIK_TELEPORT_LEFT: u32 = 28_026;
/// The balcony-phase damage immunity. upstream: `SPELL_IMMUNE_ALL` (29230).
const SPELL_GOTHIK_IMMUNE_ALL: u32 = 29_230;
/// His ground-phase nuke — his spell list's (1606001, with Harvest Soul); the boss script leaves it
/// to the list, and its spell script ([`ShadowboltGothik`]) re-casts it. upstream:
/// `SPELL_SHADOWBOLT` (29317).
const SPELL_GOTHIK_SHADOWBOLT: u32 = 29_317;
/// Stops further summoning when the event resets. upstream: `SPELL_RESET_GOTHIK_EVENT` (28035).
const SPELL_RESET_GOTHIK_EVENT: u32 = 28_035;
/// The periodic auras that summon each wave on the living side. upstream:
/// `SPELL_SUMMON_*_PERIODIC` (trainee every 20s / knight 25s / mounted knight 30s).
const SPELL_SUMMON_TRAINEE_PERIODIC: u32 = 28_007;
const SPELL_SUMMON_KNIGHT_PERIODIC: u32 = 28_009;
const SPELL_SUMMON_MOUNTED_PERIODIC: u32 = 28_011;

/// The living-side wave adds (the trainee/death-knight/rider summoned on the right side). upstream:
/// `NPC_UNREL_TRAINEE` / `NPC_UNREL_DEATH_KNIGHT` / `NPC_UNREL_RIDER`.
const NPC_UNREL_TRAINEE: u32 = 16_124;
const NPC_UNREL_DEATH_KNIGHT: u32 = 16_125;
const NPC_UNREL_RIDER: u32 = 16_126;
/// The Sub-Boss Triggers (16137) that mark the wave-add summon points — the DB seeds a cluster on
/// each side of the central gate; the balcony-phase summons land on the living (right) side.
/// upstream: `NPC_SUB_BOSS_TRIGGER` (the summon locations).
const NPC_SUB_BOSS_TRIGGER: u32 = 16_137;
/// The spectral-side adds the relay summons across the gate. upstream: `NPC_SPECT_TRAINEE` /
/// `NPC_SPECT_DEATH_KNIGHT` / `NPC_SPECT_HORSE` / `NPC_SPECT_RIDER`.
const NPC_SPECT_TRAINEE: u32 = 16_127;
const NPC_SPECT_DEATH_KNIGHT: u32 = 16_148;
const NPC_SPECT_HORSE: u32 = 16_149;
const NPC_SPECT_RIDER: u32 = 16_150;
/// The gate-open assault the instance casts on every live add when the central gate opens —
/// each side charges the other. upstream: `SPELL_SPECTRAL_ASSAULT` (28781) /
/// `SPELL_UNRELENTING_ASSAULT` (29874).
const SPELL_SPECTRAL_ASSAULT: u32 = 28_781;
const SPELL_UNRELENTING_ASSAULT: u32 = 29_874;

/// At or below this Y line is the living (right) side; beyond it is the spectral (left) side — the
/// central combat gate sits on the line. upstream: `IsInRightSideGothikArea` (`combatGate.Y >= unit.Y`).
const GOTHIK_GATE_Y: f32 = -3_360.78;
/// How far he holds from his victim once he lands for the ground phase.
/// upstream: `SetRangedMode(true, 100.f, TYPE_FULL_CASTER)`.
const GOTHIK_GROUND_HOLD_YARDS: f32 = 100.0;

/// How far Gothik's balcony reaches to find raiders to assign his adds. upstream: the room extent.
const GOTHIK_ROOM_RANGE: f32 = 200.0;

/// Whether `who` stands on Gothik's living (right) side. Absent units default to the right side.
/// upstream: `instance_naxxramas::IsInRightSideGothikArea`.
fn gothik_on_right(ctx: &ScriptCtx<'_>, who: ObjectGuid) -> bool {
    ctx.unit_position(who)
        .is_none_or(|(_, y, _, _)| y <= GOTHIK_GATE_Y)
}

/// The closest live player to `from`, room-wide. upstream: `AttackClosestEnemy`.
fn closest_player_to(ctx: &ScriptCtx<'_>, from: ObjectGuid) -> Option<ObjectGuid> {
    let (x, y, z, _) = ctx.unit_position(from)?;
    ctx.players_within_guids(GOTHIK_ROOM_RANGE)
        .into_iter()
        .filter(|&player| ctx.unit_alive(player))
        .filter_map(|player| {
            let (px, py, pz, _) = ctx.unit_position(player)?;
            let d2 = (px - x).powi(2) + (py - y).powi(2) + (pz - z).powi(2);
            Some((player, d2))
        })
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(player, _)| player)
}

/// Phases of the encounter. upstream: `PHASE_SPEECH` / `PHASE_BALCONY` / `PHASE_TELEPORTING` /
/// `PHASE_STOP_TELEPORTING`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GothikPhase {
    Speech,
    Balcony,
    Teleporting,
    StopTeleporting,
}

/// Counts a one-shot timer down; returns `true` (disarming it) on the tick it elapses.
fn tick_once(timer: &mut Option<u32>, diff: u32) -> bool {
    match timer {
        Some(rem) if *rem <= diff => {
            *timer = None;
            true
        }
        Some(rem) => {
            *rem -= diff;
            false
        }
        None => false,
    }
}

/// upstream: `boss_gothikAI`.
pub struct GothikAi {
    phase: GothikPhase,
    speech_step: usize,
    speech_ms: Option<u32>,
    trainee_ms: Option<u32>,
    knight_ms: Option<u32>,
    rider_ms: Option<u32>,
    ground_ms: Option<u32>,
    teleport_ms: Option<u32>,
    teleport_count: u8,
    /// `true` while he stands on the living (right) side. upstream: `IsInRightSideGothikArea`.
    on_right: bool,
    gate_opened: bool,
    /// upstream: `AddOnKillText(SAY_KILL)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for GothikAi {
    fn default() -> Self {
        GothikAi {
            phase: GothikPhase::Speech,
            speech_step: 0,
            speech_ms: None,
            trainee_ms: None,
            knight_ms: None,
            rider_ms: None,
            ground_ms: None,
            teleport_ms: None,
            teleport_count: 0,
            on_right: true,
            gate_opened: false,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl GothikAi {
    /// Drives the four-line intro, flipping to the balcony summon phase on the last line. upstream:
    /// the `GOTHIK_SPEECH` custom action.
    fn run_speech(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(&line) = SAY_GOTHIK_SPEECH.get(self.speech_step) else {
            return;
        };
        ctx.broadcast_text(line, None);
        self.speech_ms = match self.speech_step {
            0 => Some(4_000),
            1 => Some(6_000),
            2 => Some(5_000),
            _ => {
                self.phase = GothikPhase::Balcony;
                None
            }
        };
        self.speech_step += 1;
    }

    /// Teleports to the ground (living side), drops his immunity, and starts the ferry phase.
    /// upstream: `HandleGroundPhase`.
    fn enter_ground_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.cast_triggered_untargeted(SPELL_GOTHIK_TELEPORT_RIGHT);
        self.on_right = true;
        self.phase = GothikPhase::Teleporting;
        ctx.broadcast_text(SAY_GOTHIK_TELEPORT, None);
        ctx.remove_aura(SPELL_GOTHIK_IMMUNE_ALL);
        ctx.set_damage_immune(false);
        ctx.set_melee_enabled(true);
        ctx.set_combat_movement(true);
        ctx.set_react_state(2);
        ctx.set_combat_script(false);
        ctx.reset_threat();
        ctx.set_in_combat_with_zone();
        // He fights the ground phase as a full caster holding 100 yards — further than his own
        // room is wide, so in practice he plants himself and never walks anyone down. Nothing
        // takes him back out of that stance: his spell list (1606001) carries no ranged action, so
        // his main-spell set is empty and neither an interrupt nor a cooldown can flip him to
        // melee. upstream: `HandleGroundPhase`'s `SetRangedMode(true, 100.f, TYPE_FULL_CASTER)`.
        ctx.set_ranged_mode(true, GOTHIK_GROUND_HOLD_YARDS, RangeModeType::FullCaster);
        self.teleport_ms = Some(20_000);
        // His Harvest Soul / Shadow Bolt rotation is his spell list, which runs again now that the
        // combat script is off. upstream: `HandleGroundPhase` → `AddInitialCooldowns`.
    }

    /// Sends the two armies across the freshly-opened central gate: every live add gains the
    /// opposite side's players on its threat list, and any add without a victim charges the
    /// closest one. The instance's `SPECIAL` arm additionally casts the Side Assault spells
    /// ([`GothikSideAssault`]) on every listed add. upstream: `boss_gothikAI::HandleOpenGates`.
    fn open_gates_assault(ctx: &mut ScriptCtx<'_>) {
        const GOTHIK_ADD_ENTRIES: [u32; 7] = [
            NPC_UNREL_TRAINEE,
            NPC_UNREL_DEATH_KNIGHT,
            NPC_UNREL_RIDER,
            NPC_SPECT_TRAINEE,
            NPC_SPECT_DEATH_KNIGHT,
            NPC_SPECT_HORSE,
            NPC_SPECT_RIDER,
        ];
        let players: Vec<ObjectGuid> = ctx
            .players_within_guids(GOTHIK_ROOM_RANGE)
            .into_iter()
            .filter(|&player| ctx.unit_alive(player))
            .collect();
        for entry in GOTHIK_ADD_ENTRIES {
            for add in ctx.creatures_near(entry, GOTHIK_ROOM_RANGE) {
                if !ctx.unit_alive(add) {
                    continue;
                }
                // Cross-side players join the add's threat list (zero threat, like `AddThreat`).
                let add_right = gothik_on_right(ctx, add);
                for &player in &players {
                    if gothik_on_right(ctx, player) != add_right {
                        ctx.add_threat_from(add, player, 0.0);
                    }
                }
                // An add without a target charges the closest enemy. upstream: `AttackClosestEnemy`.
                if ctx.creature_victim(add).is_none()
                    && let Some(target) = closest_player_to(ctx, add)
                {
                    ctx.start_attack(add, target);
                }
            }
        }
    }
}

impl CreatureScript for GothikAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = GothikAi::default();
        ctx.remove_aura(SPELL_GOTHIK_IMMUNE_ALL);
        ctx.set_damage_immune(false);
        // Only attacks / is attacked once on the ground. upstream: passive + no melee/movement.
        ctx.set_react_state(0);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
        ctx.despawn_summons();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GOTHIK, ENCOUNTER_IN_PROGRESS);
        ctx.set_in_combat_with_zone();
        ctx.set_combat_script(true);
        // Unattackable on the balcony. upstream: SPELL_IMMUNE_ALL + the damage gate. Triggered, as
        // upstream means it — see UPSTREAM_BUGS.md (Script casts hand a `TriggerCastFlags` value to
        // `DoCastSpellIfCan`'s `CastFlags`).
        ctx.cast_triggered_untargeted(SPELL_GOTHIK_IMMUNE_ALL);
        ctx.set_damage_immune(true);
        self.speech_ms = Some(1_000);
        self.trainee_ms = Some(4_000);
        self.knight_ms = Some(49_000);
        self.rider_ms = Some(104_000);
        self.ground_ms = Some(4 * 60 * 1_000 + 34 * 1_000);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &GOTHIK_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GOTHIK, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_GOTHIK_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Stop the summon periodics, then hand the wing back to the instance. upstream:
        // EnterEvadeMode → SPELL_RESET_GOTHIK_EVENT + ForcedDespawn.
        ctx.cast_triggered_untargeted(SPELL_RESET_GOTHIK_EVENT);
        ctx.despawn_summons();
        ctx.map_set_data(TYPE_GOTHIK, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // A wave add pulls the whole zone as it lands whenever a living raider holds the spectral
        // (left) side; otherwise its own spawn-time side check ([`CheckGothikSide`]) decides whom it
        // charges. upstream: `JustSummoned` → `if (HasPlayersInLeftSide())
        // summoned->SetInCombatWithZone()`.
        let raider_on_left = ctx
            .players_within_guids(GOTHIK_ROOM_RANGE)
            .into_iter()
            .any(|player| ctx.unit_alive(player) && !gothik_on_right(ctx, player));
        if raider_on_left {
            ctx.creature_set_in_combat_with_zone(summon);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A slain living-side add transfers to the spectral side: it casts "To Anchor 1", which the
        // relay (target 38 → anchor spawns) hops across the gate to summon its spectral twin.
        // upstream: `SummonedCreatureJustDied` → SPELL_*_TO_ANCHOR_1.
        let anchor1 = match entry {
            NPC_UNREL_TRAINEE => SPELL_GOTHIK_RELAY_TRAINEE,
            NPC_UNREL_DEATH_KNIGHT => SPELL_GOTHIK_RELAY_KNIGHT,
            NPC_UNREL_RIDER => SPELL_GOTHIK_RELAY_RIDER,
            _ => return,
        };
        ctx.creature_cast_triggered_untargeted(summon, anchor1);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The intro speech.
        if tick_once(&mut self.speech_ms, diff) {
            self.run_speech(ctx);
        }
        // Balcony-phase wave summoning — each cast plants a self-periodic that summons its wave.
        let me = ctx.me();
        // upstream: `m_creature->CastSpell(nullptr, SPELL_SUMMON_*_PERIODIC,
        // TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)` — untriggered, beside any cast in flight.
        if tick_once(&mut self.trainee_ms, diff) {
            ctx.creature_cast_ignore_current_casted_spell_untargeted(
                me,
                SPELL_SUMMON_TRAINEE_PERIODIC,
            );
        }
        if tick_once(&mut self.knight_ms, diff) {
            ctx.creature_cast_ignore_current_casted_spell_untargeted(
                me,
                SPELL_SUMMON_KNIGHT_PERIODIC,
            );
        }
        if tick_once(&mut self.rider_ms, diff) {
            ctx.creature_cast_ignore_current_casted_spell_untargeted(
                me,
                SPELL_SUMMON_MOUNTED_PERIODIC,
            );
        }
        // The balcony → ground transition.
        if tick_once(&mut self.ground_ms, diff) {
            self.enter_ground_phase(ctx);
        }
        // Ground phase: ferry between the sides, fling Shadow Bolts, and open the gate on the cue.
        if self.phase == GothikPhase::Teleporting {
            if !self.gate_opened && (self.teleport_count >= 4 || ctx.health_pct() <= 0.30) {
                self.gate_opened = true;
                self.phase = GothikPhase::StopTeleporting;
                self.teleport_ms = None;
                // SPECIAL opens the central combat gate, merging the two sides. upstream:
                // ProcessCentralDoor.
                ctx.map_set_data(TYPE_GOTHIK, ENCOUNTER_SPECIAL);
                // ... and both armies pour across it. upstream: HandleOpenGates.
                Self::open_gates_assault(ctx);
            } else if tick_once(&mut self.teleport_ms, diff) {
                let spell = if self.on_right {
                    SPELL_GOTHIK_TELEPORT_LEFT
                } else {
                    SPELL_GOTHIK_TELEPORT_RIGHT
                };
                if ctx.cast(me, spell) {
                    self.on_right = !self.on_right;
                    self.teleport_count += 1;
                }
                self.teleport_ms = Some(20_000);
            }
        }
    }
}

/// Summon Trainee / Death Knight / Rider Periodic (28007 / 28009 / 28011) — Gothik's balcony wave
/// engine. He casts the matching periodic aura on himself when each wave arms (4 s / 49 s / 104 s
/// after the pull); the DBC ticks it every 20 s / 25 s / 30 s, and each tick summons one living-side
/// wave add at a random living-side Sub-Boss Trigger (16137). The DBC trigger spell
/// (27884 / 28008 / 28010) is a summon whose script target is that trigger; we do the summon here so
/// the wave actually spawns — and, once each add is slain, feeds the spectral-transfer relay
/// ([`GothikRelay`]) that re-enlists it across the gate. Binding an `AuraScript` suppresses the
/// engine's own trigger-spell cast, so there is no double summon.
///
/// upstream: `boss_gothik.cpp` `SPELL_SUMMON_*_PERIODIC` → the DBC summon effect targeting
/// `NPC_SUB_BOSS_TRIGGER` (the living-side summon locations).
pub struct SummonUnrelenting {
    add_entry: u32,
}

impl SummonUnrelenting {
    /// The Unrelenting Trainee wave (28007). upstream: `SPELL_SUMMON_TRAINEE_PERIODIC`.
    #[must_use]
    pub fn trainee() -> Self {
        SummonUnrelenting {
            add_entry: NPC_UNREL_TRAINEE,
        }
    }

    /// The Unrelenting Death Knight wave (28009). upstream: `SPELL_SUMMON_KNIGHT_PERIODIC`.
    #[must_use]
    pub fn knight() -> Self {
        SummonUnrelenting {
            add_entry: NPC_UNREL_DEATH_KNIGHT,
        }
    }

    /// The Unrelenting Rider wave (28011). upstream: `SPELL_SUMMON_MOUNTED_KNIGHT_PERIODIC`.
    #[must_use]
    pub fn rider() -> Self {
        SummonUnrelenting {
            add_entry: NPC_UNREL_RIDER,
        }
    }
}

impl AuraScript for SummonUnrelenting {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // Pick a random living- (right-) side Sub-Boss Trigger and spawn the wave add on it. The
        // summon is Gothik's, so his `on_summoned` sends it into the fight and the instance tracks
        // it on the unrelenting side. upstream: the summon effect's script-target selection over
        // `NPC_SUB_BOSS_TRIGGER` on the living side.
        use rand::seq::IndexedRandom;
        let triggers: Vec<ObjectGuid> = ctx
            .creatures_near(NPC_SUB_BOSS_TRIGGER, GOTHIK_ROOM_RANGE)
            .into_iter()
            .filter(|&trigger| gothik_on_right(ctx, trigger))
            .collect();
        let Some(&trigger) = triggers.choose(&mut rand::rng()) else {
            return;
        };
        let Some((x, y, z, orientation)) = ctx.unit_position(trigger) else {
            return;
        };
        // Persistent (manual-despawn): the add lives until killed — it aggros immediately, so the
        // out-of-combat timer never bites. upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN` on the summon.
        ctx.summon_at(
            self.add_entry,
            (x, y, z, orientation),
            TempSpawn::dead(),
            None,
            None,
        );
    }
}

/// Reset Gothik Event (28035) — clears the summon periodics so no more adds spawn. upstream:
/// `ResetGothikEvent`.
pub struct ResetGothikEvent;

impl SpellScript for ResetGothikEvent {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        for periodic in [
            SPELL_SUMMON_TRAINEE_PERIODIC,
            SPELL_SUMMON_KNIGHT_PERIODIC,
            SPELL_SUMMON_MOUNTED_PERIODIC,
        ] {
            ctx.creature_remove_aura(target, periodic);
        }
    }
}

/// Shadow Bolt (29317) — Gothik's ground-phase bolt. As its effect-1 script effect executes, half
/// the time he throws a second bolt at a random raider off his threat list, ignoring cooldowns, the
/// global cooldown and his current cast. The second bolt carries script value `1`, so it never
/// throws a third, and is cast from this bolt (`triggeredBy` = `spell->m_spellInfo`). upstream:
/// `boss_gothik.cpp` `ShadowboltGothik::OnEffectExecute` (`spell_shadowbolt_gothik`)
pub struct ShadowboltGothik;

impl SpellScript for ShadowboltGothik {
    fn on_effect_execute(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, eff_index: usize) {
        if eff_index != 1 || ctx.cast_value() == 1 {
            return;
        }
        // "not always"
        if urand(0, 1) == 0 {
            return;
        }
        let Some(target) = ctx.random_player_attacker_for_spell(caster, SPELL_GOTHIK_SHADOWBOLT)
        else {
            return;
        };
        ctx.cast_with_partial_trigger_flags_and_script_value(
            caster,
            Some(target),
            SPELL_GOTHIK_SHADOWBOLT,
            partial_trigger_flag::IGNORE_COOLDOWNS
                | partial_trigger_flag::IGNORE_CURRENT_CASTED_SPELL
                | partial_trigger_flag::IGNORE_GCD,
            1,
            Some(SPELL_GOTHIK_SHADOWBOLT),
        );
    }
}

/// Check Spectral Side (28749) / Check Unrelenting Side (29875) — every wave add casts its side's
/// check as it spawns (its `EventAI` spawn row), and each enemy the dummy strikes runs it once more:
/// with the central gate open (Gothik's slot past `IN_PROGRESS`) the add pulls the whole zone and
/// charges the closest enemy; while it is shut the add charges only when a living raider stands on
/// its side — the living (right) side for an Unrelenting add, the spectral (left) side for a
/// Spectral one. upstream: `CheckGothikSide` (`spell_check_gothik_side`). Its player loop `return`s
/// at the first dead raider or the first raider on the far side, so whether an add engages hangs
/// on the order of the map's player list; here any living raider on its side engages it — see
/// `UPSTREAM_BUGS.md` (Gothik's side check stops at the first raider across the gate).
pub struct CheckGothikSide {
    /// `true` for Check Unrelenting Side (29875, the living side), `false` for Check Spectral Side
    /// (28749).
    living_side: bool,
}

impl CheckGothikSide {
    /// Check Spectral Side (28749). upstream: `SPELL_CHECK_SPECTRAL_SIDE`.
    #[must_use]
    pub fn spectral() -> Self {
        CheckGothikSide { living_side: false }
    }

    /// Check Unrelenting Side (29875). upstream: `SPELL_CHECK_UNRELENTING_SIDE`.
    #[must_use]
    pub fn unrelenting() -> Self {
        CheckGothikSide { living_side: true }
    }
}

impl SpellScript for CheckGothikSide {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // "If central gate is open, attack any one (central gate is only closed during
        // IN_PROGRESS)".
        if ctx.map_get_data(TYPE_GOTHIK) == ENCOUNTER_IN_PROGRESS {
            // Else look for a target in the side the summoned NPC is.
            let living_side = self.living_side;
            let raider_on_side =
                ctx.players_within_guids(GOTHIK_ROOM_RANGE)
                    .into_iter()
                    .any(|player| {
                        ctx.unit_alive(player) && gothik_on_right(ctx, player) == living_side
                    });
            if !raider_on_side {
                return;
            }
        } else {
            ctx.creature_set_in_combat_with_zone(caster);
        }
        // upstream: `caster->AI()->AttackClosestEnemy()`.
        if let Some(enemy) = closest_player_to(ctx, caster) {
            ctx.start_attack(caster, enemy);
        }
    }
}

/// Spectral Side Assault (28781) / Unrelenting Side Assault (29874) — cast by the instance on every
/// listed wave add when Gothik's central gate opens: an add that somehow is not fighting yet joins
/// the (now merged) fight and charges the closest enemy. upstream: `GothikSideAssault`
/// (`spell_gothik_side_assault`).
pub struct GothikSideAssault;

impl SpellScript for GothikSideAssault {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `if (!unitTarget->IsInCombat()) { SetInCombatWithZone(); AttackClosestEnemy(); }`.
        if ctx.victim().is_some() {
            return;
        }
        let me = ctx.me();
        ctx.set_in_combat_with_zone();
        if let Some(target) = closest_player_to(ctx, me) {
            ctx.attack(target);
        }
    }
}

/// The "To Anchor 1" spell each slain living add casts to start the spectral-transfer relay.
/// upstream: `SPELL_A_TO_ANCHOR_1` (trainee) / `_B_` (death knight) / `_C_` (rider).
const SPELL_GOTHIK_RELAY_TRAINEE: u32 = 27_892;
const SPELL_GOTHIK_RELAY_KNIGHT: u32 = 27_928;
const SPELL_GOTHIK_RELAY_RIDER: u32 = 27_935;

/// One hop of Gothik's spectral-transfer relay (28035-style dummy effect chains). A slain living add
/// casts "To Anchor 1" (target 38 → its anchor spawn); each hop casts the next link until a spectral
/// counterpart is summoned across the gate. `caster_casts` distinguishes the two cast shapes the
/// relay uses (`target->Cast(next)` vs `caster->Cast(target, next)`). upstream: `ToAnchorOne` /
/// `ToAnchorTwo` / `ChooseRandomSkullPile` / `AnchorToSkull`.
pub struct GothikRelay {
    next: u32,
    caster_casts: bool,
}

impl GothikRelay {
    /// The target re-casts `next` on itself (To Anchor 1/2, Anchor to Skull).
    #[must_use]
    pub fn step(next: u32) -> Self {
        GothikRelay {
            next,
            caster_casts: false,
        }
    }

    /// The caster casts `next` at the target (Choose Random Skull Pile).
    #[must_use]
    pub fn caster_step(next: u32) -> Self {
        GothikRelay {
            next,
            caster_casts: true,
        }
    }
}

impl SpellScript for GothikRelay {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        if self.caster_casts {
            ctx.creature_cast_triggered(caster, target, self.next);
        } else {
            ctx.creature_cast_triggered_untargeted(target, self.next);
        }
    }
}

// ── Kel'Thuzad (boss_kelthuzad) ─────────────────────────────────────────────────────────────────
// upstream: boss_kelthuzad.cpp. The frostwyrm wing's final boss. He idles until a player crosses
// the chamber-entrance area trigger (4112), which flips his slot IN_PROGRESS and starts phase 1: a
// ~5½-minute summon gauntlet — while Kel'Thuzad channels (unattackable), each of the seven alcoves
// fills with a passive intro pack (9 Soldiers, 3 Abominations, 1 Soul Weaver, at ticks 4/9/12,
// despawned at 5m10s unless engaged), and the summon periodics call Soldiers / Abominations / Soul
// Weavers out of a random alcove at ever-faster rates ([`TriggerKtAdd`]); every second he
// force-evades (failing the encounter) if no player in the map is left alive. At 5m25s he drops
// his immunity and engages on his spell list (1599001: Frostbolt, Frost Bolt Nova, Mana
// Detonation, Shadow Fissure, Frost Blast, Chains of Kel'Thuzad). Below 40% he begs the Lich King,
// who answers by sending the Guardians of Icecrown through the windows; a 2 s watchdog then counts
// the shackled Guardians and Kel'Thuzad breaks every shackle when more than three are held. (The
// phase-1 channel is driven by a one-second tick here rather than the channel-visual self-hit.)

const SAY_KT_SUMMON_MINIONS: u32 = 12_999;
const SAY_KT_AGGRO: [u32; 3] = [12_995, 12_996, 12_997];
/// upstream: `boss_kelthuzad.cpp` `AddOnKillText(SAY_SLAY1, SAY_SLAY2)`.
const KT_ON_KILL: [KillReaction; 2] = [KillReaction::Text(13_021), KillReaction::Text(13_022)];
const SAY_KT_DEATH: u32 = 13_019;
const SAY_KT_CHAIN: [u32; 2] = [13_017, 13_018];
const SAY_KT_REQUEST_AID: u32 = 12_998;
/// His shout as he shatters the raid's shackles. upstream: `SAY_KELTHUZAD_SHACKLES_1` (13492).
const SAY_KT_SHACKLES: u32 = 13_492;
/// His coin-flip lines as his list casts Frost Blast / Mana Detonation. upstream:
/// `SAY_FROST_BLAST` / `SAY_SPECIAL1_MANA_DET`.
const SAY_KT_FROST_BLAST: u32 = 13_020;
const SAY_KT_MANA_DETONATION: u32 = 13_492;

/// The instance → Kel'Thuzad: a player crossed the chamber threshold, start the phase-1 channel.
/// upstream: the `SPELL_CHANNEL_VISUAL` (29423) cast from `instance_naxxramas::SetData`
/// (`TYPE_KELTHUZAD` `IN_PROGRESS`), whose `SpellHit` starts the gauntlet.
const EVENT_KELTHUZAD_CHANNEL: u32 = 1;

/// Phase-2 abilities — all his spell list's (1599001). upstream: the `boss_kelthuzad` spell enum.
#[cfg(test)]
const SPELL_KT_FROST_BOLT: u32 = 28_478;
#[cfg(test)]
const SPELL_KT_FROST_BOLT_NOVA: u32 = 28_479;
const SPELL_KT_CHAINS: u32 = 28_408;
const SPELL_KT_CHAINS_SCALE: u32 = 28_409;
const SPELL_KT_CHAINS_TARGET: u32 = 28_410;
const SPELL_KT_MANA_DETONATION: u32 = 27_819;
#[cfg(test)]
const SPELL_KT_SHADOW_FISSURE: u32 = 27_810;
const SPELL_KT_FROST_BLAST: u32 = 27_808;
/// The four add summons the alcove triggers cast on his behalf: a Soldier of the Frozen Wastes, an
/// Unstoppable Abomination, a Soul Weaver, and a Guardian of Icecrown. upstream:
/// `SPELL_SUMMON_TYPE_A` / `_B` / `_C` / `_D`.
const SPELL_KT_SUMMON_TYPE_A: u32 = 28_421;
const SPELL_KT_SUMMON_TYPE_B: u32 = 28_422;
const SPELL_KT_SUMMON_TYPE_C: u32 = 28_423;
const SPELL_KT_SUMMON_TYPE_D: u32 = 28_454;
/// The three phase-1 add types. upstream: `NPC_SOLDIER_FROZEN` / `NPC_UNSTOPPABLE_ABOM` /
/// `NPC_SOUL_WEAVER`.
const NPC_SOLDIER_FROZEN: u32 = 16_427;
const NPC_UNSTOPPABLE_ABOM: u32 = 16_428;
const NPC_SOUL_WEAVER: u32 = 16_429;
/// The string id tagging his seven alcove World Triggers (`creature_spawn_data_template`
/// 5330001). upstream: `GetCreatures("KEL_THUZAD_WORLD_TRIGGERS_ADDS")`.
const STRING_ID_KT_WORLD_TRIGGERS_ADDS: u32 = 5_330_001;
/// The intro packs: at channel tick 4 nine Soldiers, at 9 three Abominations, at 12 one Soul
/// Weaver — per alcove, each within 12 yd of its trigger, then wandering 3 yd around its spot.
/// upstream: the `SpellHit` tick switch → `SummonIntroCreatures(entry, count)` + `JustSummoned`'s
/// `MoveRandomAroundPoint(…, 3.f)`.
const KT_INTRO_PACKS: [(u32, u32, u32); 3] = [
    (4, NPC_SOLDIER_FROZEN, 9),
    (9, NPC_UNSTOPPABLE_ABOM, 3),
    (12, NPC_SOUL_WEAVER, 1),
];
const KT_INTRO_SPREAD_YARDS: f32 = 12.0;
const KT_INTRO_WANDER_YARDS: f32 = 3.0;
/// Phase-3 Guardian summoning. upstream: `SPELL_SUMMON_PERIODIC_D` (28453) + `SPELL_GUARDIAN_INIT`.
const SPELL_KT_SUMMON_GUARDIAN_PERIODIC: u32 = 28_453;
const SPELL_KT_GUARDIAN_INIT: u32 = 29_898;
/// The Guardian of Icecrown add. upstream: `NPC_GUARDIAN` (16441).
const NPC_GUARDIAN: u32 = 16_441;
/// The shackle watchdog: every 2 s the shackled Guardians are counted; more than three and
/// Kel'Thuzad shatters them all (Clear All Shackles, 29910). upstream: `EVENT_CLEAR_SHACKLES` /
/// `EVENT_GUARDIAN_SHACKLE` (`m_checkGuardiansTimer` = 2 s) + `MAX_SHACKLES` (3).
const KT_SHACKLE_CHECK_MS: u32 = 2_000;
const KT_MAX_SHACKLES: usize = 3;

/// The five accelerating summon periodics per add type, fastest cadence last. upstream:
/// `SPELL_SUMMON_PERIODIC_A/B/C_1..5`.
/// Each schedule is `(tick, periodic_spell)`; a `0` spell ends that type's summoning. upstream:
/// `soldierFrozenWasteSpellsTimers` / `unstoppableAbominationSpellsTimers` / `soulWeaverSpellsTimers`.
const KT_SCHEDULE_A: [(u32, u32); 6] = [
    (7, 29_410),
    (73, 29_391),
    (134, 28_425),
    (189, 29_392),
    (244, 29_409),
    (292, 0),
];
const KT_SCHEDULE_B: [(u32, u32); 6] = [
    (15, 28_426),
    (76, 29_393),
    (127, 29_394),
    (228, 29_398),
    (259, 29_411),
    (291, 0),
];
const KT_SCHEDULE_C: [(u32, u32); 5] = [
    (1, 29_399),
    (42, 29_401),
    (63, 28_427),
    (154, 29_412),
    (290, 0),
];

/// Phase 1 ends (Kel'Thuzad engages) at this tick. upstream: `MAX_CHANNEL_TICKS` (5m25s).
const KT_MAX_CHANNEL_TICKS: u32 = 5 * 60 + 25;
/// The aggro speech fires, and the unengaged phase-1 adds despawn, at this tick. upstream:
/// `MAX_SUMMON_TICKS` (5m10s).
const KT_AGGRO_TICK: u32 = 5 * 60 + 10;
/// At most this many raiders are mind-controlled by Chains (the rest is the tank). upstream:
/// `MAX_CONTROLLED_TARGETS`.
const KT_MAX_CONTROLLED: usize = 4;

/// Which stage of the fight Kel'Thuzad is in. upstream: idle-until-`SPELL_CHANNEL_VISUAL`, then
/// the channel vs. combat phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KtPhase {
    /// Waiting for the chamber areatrigger; nothing runs. upstream: no `SPELL_CHANNEL_VISUAL` yet.
    Idle,
    Channel,
    Combat,
}

/// The current scheduled summon periodic for `ticks` from a `(tick, spell)` schedule (`0` = none).
fn kt_scheduled(schedule: &[(u32, u32)], ticks: u32) -> u32 {
    let mut current = 0;
    for &(tick, spell) in schedule {
        if tick <= ticks {
            current = spell;
        } else {
            break;
        }
    }
    current
}

/// upstream: `boss_kelthuzadAI`.
pub struct KelthuzadAi {
    phase: KtPhase,
    summon_ticks: u32,
    tick_ms: u32,
    /// The summon periodic currently active for each add type (`0` = none). upstream: the
    /// `HasAura`/`StopAllSummoningForNPC` bookkeeping.
    active_a: u32,
    active_b: u32,
    active_c: u32,
    /// The living phase-1 adds raised on his behalf (intro packs and periodic calls alike), which
    /// the 5m10s sweep and an evade despawn unless they are fighting. upstream: `m_introMobsList`.
    intro_mobs: Vec<ObjectGuid>,
    guardians_started: bool,
    lich_king_ms: Option<u32>,
    stop_guardians_ms: Option<u32>,
    /// Countdown to the next shackled-Guardian census (`None` until the Lich King answers).
    /// upstream: `m_checkGuardiansTimer`, armed by `SPELL_GUARDIAN_INIT`'s `EVENT_CLEAR_SHACKLES`.
    shackle_check_ms: Option<u32>,
    /// upstream: `AddOnKillText(SAY_SLAY1, SAY_SLAY2)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for KelthuzadAi {
    fn default() -> Self {
        KelthuzadAi {
            phase: KtPhase::Idle,
            summon_ticks: 0,
            tick_ms: 1_000,
            active_a: 0,
            active_b: 0,
            active_c: 0,
            intro_mobs: Vec::new(),
            guardians_started: false,
            lich_king_ms: None,
            stop_guardians_ms: None,
            shackle_check_ms: None,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl KelthuzadAi {
    /// Latches the gauntlet open: `Idle` → `Channel`, `true` only on the transition — a repeat
    /// start (the phase-2 aggro re-flipping the slot `IN_PROGRESS`) is inert. upstream: the
    /// `SPELL_CHANNEL_VISUAL` hit starting phase 1 exactly once per attempt.
    fn begin_channel(&mut self) -> bool {
        if self.phase != KtPhase::Idle {
            return false;
        }
        self.phase = KtPhase::Channel;
        true
    }

    /// One phase-1 tick: advance the summon schedule, or transition into combat. upstream: the
    /// `SPELL_CHANNEL_VISUAL_EFFECT` `SpellHit` tick handler.
    fn channel_tick(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.summon_ticks += 1;
        if let Some(&(_, entry, count)) = KT_INTRO_PACKS
            .iter()
            .find(|&&(tick, _, _)| tick == self.summon_ticks)
        {
            Self::summon_intro_creatures(ctx, entry, count);
            return;
        }
        if self.summon_ticks == KT_AGGRO_TICK {
            // "Will leave those that for some reason are in combat". upstream: `case
            // MAX_SUMMON_TICKS` → `DespawnIntroCreatures` + the aggro line.
            self.despawn_intro_creatures(ctx);
            ctx.broadcast_text(pick(&SAY_KT_AGGRO), None);
            return;
        }
        if self.summon_ticks >= KT_MAX_CHANNEL_TICKS {
            self.start_combat(ctx);
            return;
        }
        self.update_summoning(ctx);
        // Kel'Thuzad does not enter combat until phase 2, so every tick check whether a player in
        // the map is still alive and force an evade otherwise. upstream: the
        // `GetPlayerInMap(true, false)` → `EnterEvadeMode()` default-case check.
        if !ctx
            .players_within_guids(f32::MAX) // the whole map: every player session
            .iter()
            .any(|&player| ctx.unit_alive(player))
        {
            self.channel_evade(ctx);
        }
    }

    /// Force-evades out of the phase-1 gauntlet on a wipe. `enter_evade` cannot re-enter this
    /// script's own hooks while `update` runs (the in-flight guard), so the evade cleanup —
    /// despawn the waves, fail the slot, back to the idle gate awaiting the areatrigger — runs
    /// inline. upstream: `boss_kelthuzadAI::EnterEvadeMode` (channel-aura removal +
    /// `DespawnIntroCreatures` + `BossAI::EnterEvadeMode` failing `TYPE_KELTHUZAD`).
    fn channel_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.enter_evade();
        for active in [self.active_a, self.active_b, self.active_c] {
            if active != 0 {
                let me = ctx.me();
                ctx.creature_remove_aura(me, active);
            }
        }
        self.on_evade(ctx);
        self.reset(ctx);
    }

    /// Fills each alcove with `count` passive adds of `entry`, scattered within 12 yd of its
    /// trigger; his `on_summoned` then sets each wandering. upstream: `SummonIntroCreatures`
    /// (`TEMPSPAWN_CORPSE_DESPAWN` + `SetReactState(REACT_PASSIVE)` — "intro mobs only attack if
    /// engaged or hostile target in range", which their `EventAI`'s 20 yd line-of-sight row does).
    fn summon_intro_creatures(ctx: &mut ScriptCtx<'_>, entry: u32, count: u32) {
        for trigger in ctx.creatures_with_string_id(STRING_ID_KT_WORLD_TRIGGERS_ADDS) {
            let Some((x, y, z, _)) = ctx.unit_position(trigger) else {
                continue;
            };
            for _ in 0..count {
                let (px, py, pz) = ctx.get_random_point(x, y, z, KT_INTRO_SPREAD_YARDS);
                let add = ctx.summon_at(entry, (px, py, pz, 0.0), TempSpawn::corpse(), None, None);
                ctx.set_summon_react_state(add, REACT_PASSIVE);
            }
        }
    }

    /// Despawns every listed phase-1 add still alive and out of combat, and forgets the list.
    /// upstream: `DespawnIntroCreatures`.
    fn despawn_intro_creatures(&mut self, ctx: &mut ScriptCtx<'_>) {
        for add in std::mem::take(&mut self.intro_mobs) {
            if ctx.unit_alive(add) && ctx.creature_victim(add).is_none() {
                ctx.despawn_creature_after(add, 0);
            }
        }
    }

    /// Swaps each add type's summon periodic to the current scheduled one as the rates accelerate.
    /// upstream: `UpdateSummoning`.
    fn update_summoning(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        for (schedule, active) in [
            (KT_SCHEDULE_A.as_slice(), &mut self.active_a),
            (KT_SCHEDULE_B.as_slice(), &mut self.active_b),
            (KT_SCHEDULE_C.as_slice(), &mut self.active_c),
        ] {
            let scheduled = kt_scheduled(schedule, self.summon_ticks);
            if scheduled == *active {
                continue;
            }
            if *active != 0 {
                ctx.creature_remove_aura(me, *active);
            }
            if scheduled != 0 {
                ctx.cast_triggered_at_self(scheduled);
            }
            *active = scheduled;
        }
    }

    /// Drops the channel immunity and engages. upstream: `StartPhase2`.
    fn start_combat(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = KtPhase::Combat;
        for active in [self.active_a, self.active_b, self.active_c] {
            if active != 0 {
                let me = ctx.me();
                ctx.creature_remove_aura(me, active);
            }
        }
        self.active_a = 0;
        self.active_b = 0;
        self.active_c = 0;
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.set_damage_immune(false);
        ctx.set_melee_enabled(true);
        ctx.set_combat_movement(true);
        ctx.set_in_combat_with_zone();
    }

    /// The 2 s shackled-Guardian census: more than [`KT_MAX_SHACKLES`] Guardians of Icecrown held
    /// by Shackle Undead (a `MOD_STUN` aura, covering every rank) and Kel'Thuzad yells and breaks
    /// every shackle — the raid cannot park his phase-3 reinforcements. upstream: the
    /// `EVENT_GUARDIAN_SHACKLE`/`EVENT_CLEAR_SHACKLES` census (`instance_naxxramas::Update`,
    /// `m_shackledGuardians > MAX_SHACKLES` → `SAY_KELTHUZAD_SHACKLES_1` + 29910 Clear All
    /// Shackles) fed by `GuardianPeriodic`'s `HasAuraType(SPELL_AURA_MOD_STUN)` self-reports.
    fn shackle_watchdog(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(remaining) = self.shackle_check_ms else {
            return;
        };
        if remaining > diff {
            self.shackle_check_ms = Some(remaining - diff);
            return;
        }
        self.shackle_check_ms = Some(KT_SHACKLE_CHECK_MS);
        let guardians = ctx.creatures_near(NPC_GUARDIAN, f32::MAX);
        let shackled = guardians
            .iter()
            .filter(|&&guardian| {
                ctx.unit_alive(guardian) && ctx.unit_has_aura_type(guardian, AURA_MOD_STUN)
            })
            .count();
        if shackled > KT_MAX_SHACKLES {
            ctx.broadcast_text(SAY_KT_SHACKLES, None);
            // 29910's dispel, expressed directly: the shackle *is* the stun aura on each Guardian.
            for guardian in guardians {
                ctx.remove_unit_auras_of_type(guardian, AURA_MOD_STUN);
            }
        }
    }
}

impl CreatureScript for KelthuzadAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = KelthuzadAi::default();
        // Unattackable through the channel phase. upstream: UNIT_FLAG_IMMUNE_TO_PLAYER | UNINTERACTIBLE.
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_damage_immune(true);
        ctx.set_melee_enabled(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // The slot is already IN_PROGRESS from the areatrigger; re-assert like upstream's `BossAI`.
        ctx.map_set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The instance's areatrigger start: open the phase-1 gauntlet and announce it. upstream:
        // `SpellHit` on `SPELL_CHANNEL_VISUAL` → SAY_SUMMON_MINIONS (the tick driver here is the
        // one-second timer, per the header note).
        if event == EVENT_KELTHUZAD_CHANNEL && self.begin_channel() {
            ctx.broadcast_text(SAY_KT_SUMMON_MINIONS, None);
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &KT_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_KELTHUZAD, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_KT_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `EnterEvadeMode` → `DespawnIntroCreatures` (the alcove adds raised for him are
        // the triggers' summons, not his own), then `BossAI::EnterEvadeMode`.
        self.despawn_intro_creatures(ctx);
        ctx.map_set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        ctx.despawn_summons();
    }

    fn on_spell_cast(&mut self, ctx: &mut ScriptCtx<'_>, spell: u32, _target: ObjectGuid) {
        // His lines as his list's specials go off. upstream: `OnSpellCast`. Upstream's
        // `ChainsKelThuzad` yells a second Chains line on the same cast; only this one is kept —
        // see UPSTREAM_BUGS.md (Kel'Thuzad yells his Chains line twice).
        match spell {
            SPELL_KT_CHAINS => ctx.broadcast_text(pick(&SAY_KT_CHAIN), None),
            SPELL_KT_FROST_BLAST if rand::random::<bool>() => {
                ctx.broadcast_text(SAY_KT_FROST_BLAST, None);
            }
            SPELL_KT_MANA_DETONATION if rand::random::<bool>() => {
                ctx.broadcast_text(SAY_KT_MANA_DETONATION, None);
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // Parked until the chamber areatrigger starts the encounter (the instance's notify).
        // upstream: nothing runs before the `SPELL_CHANNEL_VISUAL` hit.
        if self.phase == KtPhase::Idle {
            return;
        }
        // Phase 1: the one-second channel tick driving the wave summons.
        if self.phase == KtPhase::Channel {
            if self.tick_ms <= diff {
                self.tick_ms = 1_000;
                self.channel_tick(ctx);
            } else {
                self.tick_ms -= diff;
            }
            return;
        }
        // Phase 2: his spell list fights; the script only watches for phase 3.
        if ctx.victim().is_none() {
            return;
        }
        // Phase 3: below 40% he begs the Lich King, who sends the Guardians of Icecrown.
        if !self.guardians_started && ctx.health_pct() < 0.40 {
            self.guardians_started = true;
            ctx.broadcast_text(SAY_KT_REQUEST_AID, None);
            self.lich_king_ms = Some(4_000);
        }
        if tick_once(&mut self.lich_king_ms, diff) {
            ctx.cast_triggered_untargeted(SPELL_KT_SUMMON_GUARDIAN_PERIODIC);
            ctx.cast_triggered_untargeted(SPELL_KT_GUARDIAN_INIT);
            self.stop_guardians_ms = Some(55_000);
            // GUARDIAN_INIT starts the shackle census. upstream: 29898 → EVENT_CLEAR_SHACKLES →
            // `m_checkGuardiansTimer = 2 * IN_MILLISECONDS`.
            self.shackle_check_ms = Some(KT_SHACKLE_CHECK_MS);
        }
        if tick_once(&mut self.stop_guardians_ms, diff) {
            let me = ctx.me();
            ctx.creature_remove_aura(me, SPELL_KT_SUMMON_GUARDIAN_PERIODIC);
        }
        self.shackle_watchdog(ctx, diff);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Reached both for his own intro packs and for the adds his alcove triggers and windows
        // raise on his behalf ([`TriggerKtAdd`]). upstream: `JustSummoned`.
        match entry {
            // A Guardian of Icecrown comes in fighting.
            NPC_GUARDIAN => ctx.creature_set_in_combat_with_zone(summon),
            // A phase-1 add stays in its alcove: listed for the sweep, silent on a pull, milling
            // about its spot.
            NPC_SOLDIER_FROZEN | NPC_UNSTOPPABLE_ABOM | NPC_SOUL_WEAVER => {
                self.intro_mobs.push(summon);
                ctx.set_creature_no_call_for_assistance(summon);
                if let Some((x, y, z, _)) = ctx.unit_position(summon) {
                    ctx.creature_wander_around(summon, x, y, z, KT_INTRO_WANDER_YARDS);
                }
            }
            _ => {}
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // upstream: `SummonedCreatureJustDied` → `m_introMobsList.erase`.
        self.intro_mobs.retain(|&add| add != summon);
    }
}

/// Summon Type A / B / C / D Trigger (28415 / 28416 / 28417 / 28455) — the alcove trigger (or, for a
/// Guardian, the window's Invisible Man) the summon periodic picked calls its add on Kel'Thuzad's
/// behalf, so his AI hears the summon. Bound once per id, each carrying its own summon. upstream:
/// `TriggerKTAdd` (`spell_trigger_KT_add`) — `unitTarget->CastSpell(nullptr, summonId,
/// TRIGGERED_OLD_TRIGGERED, nullptr, nullptr, spell->GetCaster()->GetObjectGuid())` over its
/// per-spell-id switch.
pub struct TriggerKtAdd {
    summon: u32,
}

impl TriggerKtAdd {
    /// 28415 → a Soldier of the Frozen Wastes (28421).
    #[must_use]
    pub fn soldier() -> Self {
        TriggerKtAdd {
            summon: SPELL_KT_SUMMON_TYPE_A,
        }
    }

    /// 28416 → an Unstoppable Abomination (28422).
    #[must_use]
    pub fn abomination() -> Self {
        TriggerKtAdd {
            summon: SPELL_KT_SUMMON_TYPE_B,
        }
    }

    /// 28417 → a Soul Weaver (28423).
    #[must_use]
    pub fn soul_weaver() -> Self {
        TriggerKtAdd {
            summon: SPELL_KT_SUMMON_TYPE_C,
        }
    }

    /// 28455 → a Guardian of Icecrown (28454).
    #[must_use]
    pub fn guardian() -> Self {
        TriggerKtAdd {
            summon: SPELL_KT_SUMMON_TYPE_D,
        }
    }
}

impl SpellScript for TriggerKtAdd {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let trigger = ctx.me();
        ctx.creature_cast_triggered_for_untargeted(trigger, self.summon, caster);
    }
}

/// Chains of Kel'Thuzad (28408) — mind-controls up to four random raiders (plus, in effect, leaves
/// the tank free to be charmed by the boss's own follow-up). upstream: `ChainsKelThuzad`.
pub struct ChainsKelThuzad;

impl SpellScript for ChainsKelThuzad {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        use rand::seq::SliceRandom;
        let mut players = ctx.players_within_guids(100.0);
        // Never charm so many that the whole raid is taken. upstream: the `<= MAX` bail.
        if players.len() <= KT_MAX_CONTROLLED {
            return;
        }
        players.shuffle(&mut rand::rng());
        players.truncate(KT_MAX_CONTROLLED);
        for target in players {
            ctx.creature_cast_triggered(caster, target, SPELL_KT_CHAINS_TARGET);
            ctx.creature_cast_triggered_at_self(target, SPELL_KT_CHAINS_SCALE);
        }
    }
}

/// Frost Blast (27808) — the encasing stun whose every tick deals 26% of the victim's maximum
/// health. upstream: `FrostBlast::OnPeriodicTrigger` (the custom-damage `SPELL_FROST_BLAST_DAMAGE`).
pub struct FrostBlast;

impl AuraScript for FrostBlast {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let holder = ctx.me();
        let max = ctx.unit_max_health(holder);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "26% of a u32 health pool stays in range"
        )]
        let damage = (f64::from(max) * 0.26).round() as u32;
        // upstream casts SPELL_FROST_BLAST_DAMAGE (29879) with this computed base; the net is the damage.
        ctx.deal_damage(holder, damage);
    }
}

// ── Guardian of Icecrown (npc_icecrown_guardian) ─────────────────────────────────────────────────
// upstream: boss_kelthuzad.cpp npc_icecrown_guardian. The undead guards Kel'Thuzad begs the Lich
// King for in phase 3: a melee add wearing a passive self-buff that leeches via Blood Tap — recast
// whenever it switches targets or lands a killing blow. It drops Blood Tap and despawns on a wipe.

const SPELL_GUARDIAN_PASSIVE: u32 = 29_897;
const SPELL_BLOOD_TAP: u32 = 28_470;
/// How often it re-checks whether its tank changed. upstream: `m_checkCurrentVictimTimer` (2s).
const GUARDIAN_CHECK_MS: u32 = 2_000;

/// upstream: `npc_icecrown_guardianAI`.
#[derive(Default)]
pub struct IcecrownGuardianAi {
    /// The tank it last Blood-Tapped, so a target switch re-applies it. upstream: `m_victimGuid`.
    victim: Option<ObjectGuid>,
    /// Countdown to the next target re-check. upstream: `m_checkCurrentVictimTimer`.
    check_ms: u32,
}

impl CreatureScript for IcecrownGuardianAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.victim = None;
        self.check_ms = GUARDIAN_CHECK_MS;
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_GUARDIAN_PASSIVE, CAST_AURA_NOT_PRESENT)` —
        // untriggered, and only while he lacks it.
        ctx.cast_with_flags(None, SPELL_GUARDIAN_PASSIVE, cast_flag::AURA_NOT_PRESENT);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe sheds Blood Tap and removes the add. upstream: EnterEvadeMode (remove Blood Tap) +
        // JustReachedHome (ForcedDespawn).
        ctx.remove_aura(SPELL_BLOOD_TAP);
        ctx.despawn();
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        // A killing blow leeches anew off the next target. upstream: KilledUnit → Blood Tap.
        if let Some(target) = ctx.victim() {
            ctx.cast(target, SPELL_BLOOD_TAP);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(current) = ctx.victim() else {
            return;
        };
        if self.check_ms > diff {
            self.check_ms -= diff;
            return;
        }
        self.check_ms = GUARDIAN_CHECK_MS;
        // The first target is only recorded; a later switch re-applies Blood Tap. upstream: the
        // `!m_victimGuid` record vs the `m_victimGuid != GetVictim()` recast.
        if self.victim.is_none() {
            self.victim = Some(current);
        } else if self.victim != Some(current) {
            ctx.cast(current, SPELL_BLOOD_TAP);
            self.victim = Some(current);
        }
    }
}

// ── npc_diseased_maggot (Heigan's room maggots) ──────────────────────────────────────────────────
// upstream: boss_heigan.cpp npc_diseased_maggot (the Diseased + Rotting Maggots). A plain melee add
// that leashes itself out of Heigan's dance floor: every 3s it checks for a World Trigger within
// 45 yd (the one at the room centre) and force-evades if found, so the maggots can't be dragged into
// the eruption zone.

const NPC_WORLD_TRIGGER: u32 = 15_384;
const MAGGOT_RESET_CHECK_MS: u32 = 3_000;
const MAGGOT_TRIGGER_RANGE: f32 = 45.0;

/// upstream: `npc_diseased_maggotAI`.
#[derive(Default)]
pub struct DiseasedMaggotAi {
    /// Countdown to the next room-centre proximity check. upstream: `m_resetCheckTimer`.
    check_ms: u32,
}

impl CreatureScript for DiseasedMaggotAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.check_ms = MAGGOT_RESET_CHECK_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        if self.check_ms > diff {
            self.check_ms -= diff;
            return;
        }
        self.check_ms = MAGGOT_RESET_CHECK_MS;
        // Too close to the room-centre trigger — leash back out of Heigan's eruption floor.
        if ctx
            .nearest_creature(NPC_WORLD_TRIGGER, MAGGOT_TRIGGER_RANGE)
            .is_some()
        {
            ctx.enter_evade();
        }
    }
}

// ── npc_living_poison (Grobbulus's poison blobs) ─────────────────────────────────────────────────
// upstream: naxxramas.cpp npc_living_poison. A crawling poison blob that never melees and never
// chases — the instant any unit wanders within ~4yd it self-destructs (Explode), dealing heavy AoE
// and killing itself.

const SPELL_LIVING_POISON_EXPLODE: u32 = 28_433;
/// The blob, and the Naxxramas Trigger in Patchwerk's corridor whose arrival starts the stream
/// across it. upstream: `NPC_LIVING_POISON` / `NPC_NAXXRAMAS_TRIGGER`.
const NPC_LIVING_POISON: u32 = 16_027;
const NPC_NAXXRAMAS_TRIGGER: u32 = 16_082;
/// The poison-cloud trigger lining Patchwerk's corridor. upstream: `NPC_TOXIC_TUNNEL`.
const NPC_TOXIC_TUNNEL: u32 = 16_400;
const NAXXRAMAS_MAP_ID: u32 = 533;
/// Three blobs every 5 s, each gone 15 s after it sets off. upstream: `m_livingPoisonTimer = 5000`
/// + `ForcedDespawn(15000)`.
const LIVING_POISON_INTERVAL_MS: u32 = 5_000;
const LIVING_POISON_LIFETIME_MS: u32 = 15_000;
/// The three north-wall starts, and the three south-wall ends they cross to. upstream:
/// `naxxramas.h` `livingPoisonPositions` (`[0..2]` starts, `[3..5]` ends).
const LIVING_POISON_STARTS: [(f32, f32, f32, f32); 3] = [
    (3128.692, -3119.211, 293.346, 4.725_505),
    (3154.432, -3125.669, 293.408, 4.456_693),
    (3175.614, -3134.716, 293.282, 4.244_928),
];
const LIVING_POISON_ENDS: [(f32, f32, f32); 3] = [
    (3128.709, -3157.404, 293.323_8),
    (3145.881, -3158.563, 293.321_6),
    (3157.736, -3164.859, 293.287_4),
];
/// `REACT_PASSIVE` — the blob never picks a target (the upstream empty `AttackStart`). upstream:
/// CreatureAI.h.
const REACT_PASSIVE: u8 = 0;
const LIVING_POISON_RANGE: f32 = 4.0;

/// upstream: `npc_living_poisonAI`.
#[derive(Default)]
pub struct LivingPoisonAi;

impl CreatureScript for LivingPoisonAi {
    /// upstream: `npc_living_poisonAI::AttackStart(Unit*) override {}`.
    fn refuses_attack(&self) -> bool {
        true
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // It neither swings nor chases — it only sits and explodes. upstream: SetMeleeEnabled(false)
        // + the empty AttackStart.
        ctx.set_melee_enabled(false);
        ctx.set_react_state(REACT_PASSIVE);
    }

    fn reacts_to_sight(&self) -> bool {
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // Anything within ~4yd trips the blob. upstream: the GetDistance2d <= 4 → Explode.
        if ctx.within_dist(who, LIVING_POISON_RANGE) {
            ctx.cast_triggered_at_self(SPELL_LIVING_POISON_EXPLODE);
        }
    }
}

// ── npc_stoneskin_gargoyle ───────────────────────────────────────────────────────────────────────
// upstream: naxxramas.cpp npc_stoneskin_gargoyle. The hall statues: a gargoyle whose default
// movement is idle holds Stone Form (uninteractible + immune to players) until a player wanders
// within 17 yd, whereupon it sheds its stone and fights — Acid Volley on a timer (skipped by the
// one patrolling gargoyle on the upper ledge) and a Stoneskin self-buff (with a strange-noise
// emote) whenever it is below 30% health without one; past its hall corner it resets (the
// coord-based `leashing_check`) and stones up again once home.

const SPELL_GARGOYLE_STONEFORM: u32 = 29_154;
const SPELL_GARGOYLE_STEALTH_DETECTION: u32 = 18_950;
const SPELL_GARGOYLE_ACID_VOLLEY: u32 = 29_325;
const SPELL_GARGOYLE_STONESKIN: u32 = 28_995;
const SAY_GARGOYLE_NOISE: u32 = 10_755;
const GARGOYLE_WAKE_RANGE: f32 = 17.0;
const GARGOYLE_STONESKIN_PCT: f32 = 0.30;
const GARGOYLE_ACID_VOLLEY_MS: u32 = 8_000;
/// `IDLE_MOTION_TYPE`. upstream: MotionMaster.h `MovementGeneratorType`.
const IDLE_MOTION_TYPE: u8 = 0;
/// `UNIT_FLAG_SPAWNING`. upstream: Unit.h.
const UNIT_FLAG_SPAWNING: u32 = 0x0000_0002;

/// Whether the gargoyle's Stoneskin is due. Strictly below the threshold: a gargoyle sitting on
/// exactly 30% of its pool has not hardened yet.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.cpp`
/// `npc_stoneskin_gargoyleAI::UpdateAI`'s `m_creature->GetHealthPercent() < 30.0f`.
fn gargoyle_hardens(health_pct: f32) -> bool {
    health_pct < GARGOYLE_STONESKIN_PCT
}

/// upstream: `npc_stoneskin_gargoyleAI`.
#[derive(Default)]
pub struct StoneskinGargoyleAi {
    /// Countdown to the next Acid Volley. upstream: `acidVolleyTimer`.
    acid_volley_ms: u32,
    /// Whether this gargoyle casts Acid Volley at all — every one but the patrolling gargoyle on
    /// the upper ledge. upstream: `canCastVolley`, decided in `Aggro`.
    can_cast_volley: bool,
}

/// The hall corner past which a Stoneskin Gargoyle is out of its post and resets. upstream:
/// `naxxramas.cpp` `gargoyleResetCoords`.
const GARGOYLE_RESET_COORDS: (f32, f32, f32) = (2_963.0, -3_476.0, 297.6);

impl StoneskinGargoyleAi {
    /// A gargoyle standing idle turns to stone: uninteractible and immune to players until a
    /// player wakes it. upstream: `npc_stoneskin_gargoyleAI::TryStoneForm`.
    fn try_stone_form(ctx: &mut ScriptCtx<'_>) {
        if ctx.default_movement_type() == IDLE_MOTION_TYPE
            && ctx.cast_with_flags(
                None,
                SPELL_GARGOYLE_STONEFORM,
                cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
            )
        {
            ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
            // upstream: `SetImmuneToPlayer(true)`.
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        }
    }
}

impl CreatureScript for StoneskinGargoyleAi {
    fn leashing_check(&self, _respawn: (f32, f32, f32), x: f32, y: f32, z: f32) -> Option<bool> {
        // upstream: the constructor's `SetLeashingCheck`.
        let (line_x, line_y, line_z) = GARGOYLE_RESET_COORDS;
        Some(x > line_x && y > line_y && z > line_z)
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.acid_volley_ms = 4_000;
        self.can_cast_volley = false;
        Self::try_stone_form(ctx);
        ctx.cast_with_flags(
            None,
            SPELL_GARGOYLE_STEALTH_DETECTION,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `JustReachedHome` → `TryStoneForm`.
        Self::try_stone_form(ctx);
    }

    fn reacts_to_sight(&self) -> bool {
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // Only the stone-form sight is the script's: unstoned, the gargoyle aggroes through the
        // engine's own proximity scan (`ScriptedAI::MoveInLineOfSight`), which the stone's
        // UNINTERACTIBLE + IMMUNE_TO_PLAYER hold off. upstream: the
        // `HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNINTERACTIBLE)` branch — a player, out of combat,
        // within 17 yd, not feigning death, in line of sight.
        if ctx.has_unit_flag(UNIT_FLAG_UNINTERACTIBLE)
            && who.is_player()
            && !ctx.creature_in_combat(ctx.me())
            && ctx.within_dist(who, GARGOYLE_WAKE_RANGE)
            && !ctx.unit_has_aura_type(who, AURA_FEIGN_DEATH)
            && ctx.within_los(who)
        {
            ctx.attack(who);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if ctx.has_unit_flag(UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_SPAWNING) {
            ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
            // upstream: `SetImmuneToPlayer(false)`.
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        }
        // Every gargoyle volleys but the one patrolling the upper ledge. upstream:
        // `GetDefaultMovementType() == IDLE_MOTION_TYPE || respawnZ < gargoyleResetCoords.z`.
        let respawn_z = ctx.respawn_coord().map_or(f32::MAX, |(_, _, z, _)| z);
        if ctx.default_movement_type() == IDLE_MOTION_TYPE || respawn_z < GARGOYLE_RESET_COORDS.2 {
            self.can_cast_volley = true;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Stoneskin (+ a strange noise) below 30% health, whenever it is not already up.
        if gargoyle_hardens(ctx.health_pct())
            && !ctx.has_aura(SPELL_GARGOYLE_STONESKIN)
            && ctx.cast(me, SPELL_GARGOYLE_STONESKIN)
        {
            ctx.broadcast_text(SAY_GARGOYLE_NOISE, None);
        }
        // Acid Volley (a room-wide nature splash), strictly once the timer is past zero.
        if self.can_cast_volley {
            if self.acid_volley_ms < diff {
                if ctx.cast(me, SPELL_GARGOYLE_ACID_VOLLEY) {
                    self.acid_volley_ms = GARGOYLE_ACID_VOLLEY_MS;
                }
            } else {
                self.acid_volley_ms -= diff;
            }
        }
    }
}

// ── Heigan the Unclean (boss_heigan) — the AI dance spine ───────────────────────────────────────
// upstream: boss_heigan.cpp. The plague wing's eruption-dance boss. He alternates a 90s ground phase
// (taunts, the slow eruption cadence) with a 45s platform phase (he teleports up, channels Plague
// Cloud, and the eruptions quicken). His Decrepit Fever / Mana Burn / Teleport Trigger rotation is
// the data-driven spell list (1593601); the script never casts them itself. The eruptions sweep the four floor
// quadrants in the back-and-forth pattern [0,1,2,3,2,1] — the safety dance. (This is the phase
// cadence + abilities + the eruption sweep cast through the plague-wave trigger; the eruption DAMAGE
// itself is the floor-trap GOs the quadrant spells `ACTIVATE_OBJECT` — the effect-86 GO-trap
// subsystem is the next engine piece.)

const SAY_HEIGAN_AGGRO: [u32; 3] = [13_041, 13_042, 13_043];
const SAY_HEIGAN_SLAY: u32 = 13_045;
/// upstream: `boss_heigan.cpp` `AddOnKillText(SAY_SLAY)`.
const HEIGAN_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_HEIGAN_SLAY)];
const SAY_HEIGAN_TAUNT: [u32; 4] = [13_046, 13_047, 13_048, 13_050];
const SAY_HEIGAN_CHANNELING: u32 = 13_049;
const SAY_HEIGAN_DEATH: u32 = 13_044;

/// His central plague-wave trigger NPC (the eruptions are cast through it). upstream: `NPC_PLAGUE_WAVE`.
const NPC_PLAGUE_WAVE: u32 = 17_293;

/// His list's two ground-phase debuffs — named for the tests that pin that the script leaves them
/// to the list. upstream: `SPELL_DECREPIT_FEVER` / `SPELL_MANA_BURN`.
#[cfg(test)]
const SPELL_DECREPIT_FEVER: u32 = 29_998;
#[cfg(test)]
const SPELL_HEIGAN_MANA_BURN: u32 = 29_310;
const SPELL_HEIGAN_TELEPORT_SELF: u32 = 30_211;
const SPELL_PLAGUE_CLOUD: u32 = 29_350;
/// The four floor-quadrant eruptions. upstream: spells 30116-30119 (each `ACTIVATE_OBJECT`s its
/// quadrant's floor traps).
const SPELL_HEIGAN_ERUPTION: [u32; 4] = [30_116, 30_117, 30_118, 30_119];
/// The quadrant sweep order — out to the far corner then back. upstream: `spellForTick`.
const HEIGAN_ERUPTION_PATTERN: [usize; 6] = [0, 1, 2, 3, 2, 1];
/// The plague-wave controller auras planted on the central trigger — the slow one ticks every 10s
/// (ground), the fast every 3s (platform). upstream: `SPELL_PLAGUE_WAVE_SLOW` / `_FAST`.
const SPELL_PLAGUE_WAVE_SLOW: u32 = 29_351;
const SPELL_PLAGUE_WAVE_FAST: u32 = 30_114;
/// How long each phase lasts. upstream: the 90s platform action + the 45s ground return.
const HEIGAN_GROUND_MS: u32 = 90_000;
const HEIGAN_PLATFORM_MS: u32 = 45_000;

/// Which half of the dance Heigan is in. upstream: `PHASE_GROUND` / `PHASE_PLATFORM`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeiganPhase {
    Ground,
    Platform,
}

/// upstream: `boss_heiganAI`.
pub struct HeiganAi {
    /// Where he is: on the platform only once his Teleport Self went off. upstream: `m_phase`.
    phase: HeiganPhase,
    /// Which half of the dance the phase clock is running: the platform half starts whether or not
    /// the teleport went off (`HandlePlatformPhase` arms `HEIGAN_PHASE_GROUND` either way), and its
    /// end runs `HandleGroundPhase`. upstream: the `HEIGAN_PHASE_PLATFORM` / `HEIGAN_PHASE_GROUND`
    /// timers.
    clock: HeiganPhase,
    phase_ms: u32,
    taunt_ms: u32,
    /// Countdown to the first (slow) eruption sweep after the pull. upstream: the
    /// `HEIGAN_ERUPTIONS` custom action, armed for 5 s by `Aggro`.
    eruptions_ms: Option<u32>,
    /// Countdown to sealing his entrance after the pull. upstream: the `HEIGAN_DOOR` custom action,
    /// armed for 15 s by `Aggro`.
    door_ms: Option<u32>,
    /// Countdown to his Plague Cloud channel once he reaches the platform. upstream: the
    /// `HEIGAN_CHANNELING` custom action (`TIMER_COMBAT_COMBAT`), armed for 100 ms by
    /// `HandlePlatformPhase`.
    channeling_ms: Option<u32>,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for HeiganAi {
    fn default() -> Self {
        HeiganAi {
            phase: HeiganPhase::Ground,
            clock: HeiganPhase::Ground,
            phase_ms: HEIGAN_GROUND_MS,
            taunt_ms: urand(25_000, 90_000),
            eruptions_ms: None,
            door_ms: None,
            channeling_ms: None,
            on_kill: OnKillReactions::default(),
        }
    }
}

/// How long after the pull the floor starts erupting. upstream: `ResetTimer(HEIGAN_ERUPTIONS, 5s)`.
const HEIGAN_FIRST_ERUPTION_MS: u32 = 5_000;
/// How long after he lands on the platform the fast sweep starts. upstream: `HandlePlatformPhase`'s
/// `ResetTimer(HEIGAN_ERUPTIONS, 3000u)`.
const HEIGAN_PLATFORM_ERUPTION_DELAY_MS: u32 = 3_000;
/// How long after he lands on the platform he channels Plague Cloud. upstream:
/// `HandlePlatformPhase`'s `ResetTimer(HEIGAN_CHANNELING, 100u)`.
const HEIGAN_CHANNELING_DELAY_MS: u32 = 100;
/// How long after he returns to the ground the slow sweep restarts. upstream: `HandleGroundPhase`'s
/// `ResetTimer(HEIGAN_ERUPTIONS, 100u)`.
const HEIGAN_GROUND_ERUPTION_DELAY_MS: u32 = 100;
/// His first taunt after he returns to the ground. upstream: `HandleGroundPhase`'s
/// `ResetCombatAction(HEIGAN_TAUNT, 5000)`.
const HEIGAN_GROUND_TAUNT_DELAY_MS: u32 = 5_000;
/// How long after the pull Heigan seals his entrance. upstream: `ResetTimer(HEIGAN_DOOR, 15s)`.
const HEIGAN_DOOR_CLOSE_MS: u32 = 15_000;
/// Heigan → instance: seal the entrance now. A signal kind past the encounter slots, so it stores
/// nothing. upstream: `boss_heiganAI::CloseEntrance` (`SetGoState(GO_STATE_READY)` on the stored
/// `GO_PLAG_HEIG_ENTRY_DOOR`).
const DATA_HEIGAN_CLOSE_ENTRANCE: u32 = 100;

impl HeiganAi {
    /// Plants the given plague-wave controller on the central trigger (clearing the other first), so
    /// it begins ticking the floor-quadrant sweep. upstream: `StartEruptions`.
    fn start_eruptions(ctx: &mut ScriptCtx<'_>, controller: u32) {
        let Some(&trigger) = ctx.creatures_near(NPC_PLAGUE_WAVE, 120.0).first() else {
            return;
        };
        ctx.creature_remove_aura(trigger, SPELL_PLAGUE_WAVE_SLOW);
        ctx.creature_remove_aura(trigger, SPELL_PLAGUE_WAVE_FAST);
        ctx.creature_cast_triggered_at_self(trigger, controller);
    }

    /// Clears both controllers from the trigger, halting the eruptions. upstream: `StopEruptions`.
    fn stop_eruptions(ctx: &mut ScriptCtx<'_>) {
        let Some(&trigger) = ctx.creatures_near(NPC_PLAGUE_WAVE, 120.0).first() else {
            return;
        };
        ctx.creature_remove_aura(trigger, SPELL_PLAGUE_WAVE_SLOW);
        ctx.creature_remove_aura(trigger, SPELL_PLAGUE_WAVE_FAST);
    }

    /// Switches between the ground and platform halves of the dance. upstream: `HandlePlatformPhase`
    /// / `HandleGroundPhase`.
    fn switch_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.clock {
            HeiganPhase::Ground => {
                self.clock = HeiganPhase::Platform;
                self.phase_ms = HEIGAN_PLATFORM_MS;
                ctx.set_combat_movement(false);
                ctx.set_melee_enabled(false);
                // He only moves to the platform when his (untriggered) Teleport Self goes off; one
                // refused because he is mid-cast leaves him on the ground until the clock's
                // platform half runs out. upstream: `HandlePlatformPhase`
                // (`DoCastSpellIfCan(nullptr, SPELL_TELEPORT_SELF) == CAST_OK`).
                if ctx.cast_with_flags(None, SPELL_HEIGAN_TELEPORT_SELF, 0) {
                    // The ground sweep stops at once; the fast one waits 3 s so the raid can reach
                    // the first safe zone, and he begins channelling 100 ms after landing.
                    // upstream: `HandlePlatformPhase` (`StopEruptions()`,
                    // `ResetTimer(HEIGAN_ERUPTIONS, 3000u)`, `ResetTimer(HEIGAN_CHANNELING, 100u)`).
                    Self::stop_eruptions(ctx);
                    self.phase = HeiganPhase::Platform;
                    self.eruptions_ms = Some(HEIGAN_PLATFORM_ERUPTION_DELAY_MS);
                    self.channeling_ms = Some(HEIGAN_CHANNELING_DELAY_MS);
                }
            }
            HeiganPhase::Platform => {
                // upstream: `HandleGroundPhase` — the taunts resume 5 s out, his channel is cut,
                // and the floor goes quiet for 100 ms before the slow sweep restarts. (Its
                // `AddInitialCooldowns` re-roll of the spell list's first-cast delays has no
                // `ScriptCtx` entry yet.)
                self.taunt_ms = HEIGAN_GROUND_TAUNT_DELAY_MS;
                ctx.interrupt_non_melee_spells();
                ctx.set_combat_movement(true);
                ctx.set_melee_enabled(true);
                Self::stop_eruptions(ctx);
                self.clock = HeiganPhase::Ground;
                self.phase = HeiganPhase::Ground;
                self.eruptions_ms = Some(HEIGAN_GROUND_ERUPTION_DELAY_MS);
                self.phase_ms = HEIGAN_GROUND_MS;
            }
        }
    }
}

/// Beyond this X-line Heigan is outside his room and resets. upstream: `boss_heigan.cpp` `resetX`.
const HEIGAN_RESET_X: f32 = 2_825.0;
/// How far from his spawn he may be dragged before he resets. upstream: the leash check's `90.f`.
const HEIGAN_LEASH_YD: f32 = 90.0;

impl CreatureScript for HeiganAi {
    fn leashing_check(&self, respawn: (f32, f32, f32), x: f32, y: f32, _z: f32) -> Option<bool> {
        // upstream: the constructor's `SetLeashingCheck` → `GetDistance2d(respawn) > 90 ||
        // x > resetX`.
        let from_spawn = (x - respawn.0).hypot(y - respawn.1);
        Some(from_spawn > HEIGAN_LEASH_YD || x > HEIGAN_RESET_X)
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = HeiganAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_HEIGAN, ENCOUNTER_IN_PROGRESS);
        ctx.broadcast_text(pick(&SAY_HEIGAN_AGGRO), None);
        // The slow ground-phase eruption sweep starts 5 s in, and the entrance stays open 15 s for
        // stragglers. upstream: `Aggro`'s two `ResetTimer`s.
        self.eruptions_ms = Some(HEIGAN_FIRST_ERUPTION_MS);
        self.door_ms = Some(HEIGAN_DOOR_CLOSE_MS);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &HEIGAN_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_HEIGAN, ENCOUNTER_DONE);
        ctx.broadcast_text(SAY_HEIGAN_DEATH, None);
        Self::stop_eruptions(ctx);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_HEIGAN, ENCOUNTER_FAIL);
        Self::stop_eruptions(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The two custom actions tick in and out of combat alike (upstream's default
        // `TIMER_ALWAYS`); `Reset` disarms them.
        if tick_once(&mut self.eruptions_ms, diff) {
            let controller = if self.phase == HeiganPhase::Ground {
                SPELL_PLAGUE_WAVE_SLOW
            } else {
                SPELL_PLAGUE_WAVE_FAST
            };
            Self::start_eruptions(ctx, controller);
        }
        if tick_once(&mut self.door_ms, diff) {
            ctx.map_set_data(DATA_HEIGAN_CLOSE_ENTRANCE, 0);
        }
        if ctx.victim().is_none() {
            return;
        }
        // upstream: `HandleChanneling` (`TIMER_COMBAT_COMBAT`).
        if tick_once(&mut self.channeling_ms, diff) {
            ctx.broadcast_text(SAY_HEIGAN_CHANNELING, None);
            ctx.cast_with_flags(None, SPELL_PLAGUE_CLOUD, 0);
        }
        // The ground ↔ platform phase clock.
        if self.phase_ms <= diff {
            self.switch_phase(ctx);
        } else {
            self.phase_ms -= diff;
        }
        // Ground-phase taunts (he is silent on the platform). upstream: `HandlePlatformPhase`
        // disables `HEIGAN_TAUNT`, whether or not the teleport went off.
        if self.clock != HeiganPhase::Ground {
            return;
        }
        if self.taunt_ms <= diff {
            ctx.broadcast_text(pick(&SAY_HEIGAN_TAUNT), None);
            self.taunt_ms = urand(25_000, 90_000);
        } else {
            self.taunt_ms -= diff;
        }
    }
}

/// The far-corner teleport each raider Teleport Trigger strikes casts on himself. upstream:
/// `SPELL_TELEPORT_PLAYERS` (29273, `spell_target_position` 2905.63, -3769.96 on map 533).
const SPELL_HEIGAN_TELEPORT_PLAYERS: u32 = 29_273;
/// At most this many raiders are ported per Teleport Trigger. upstream: `MAX_PLAYERS_TELEPORT`.
const HEIGAN_MAX_PLAYERS_TELEPORT: u32 = 3;

/// Teleport Trigger (29499) — his list's every-35-45 s cast strikes at most three raiders, and each
/// ports himself to the far corner of the eruption floor. upstream: `TeleportTrigger`
/// (`spell_teleport_trigger`) — `OnInit` → `SetMaxAffectedTargets(MAX_PLAYERS_TELEPORT)`,
/// `OnEffectExecute` → `target->CastSpell(target, SPELL_TELEPORT_PLAYERS, TRIGGERED_OLD_TRIGGERED)`.
pub struct TeleportTrigger;

impl SpellScript for TeleportTrigger {
    fn max_affected_targets(&self) -> Option<u32> {
        Some(HEIGAN_MAX_PLAYERS_TELEPORT)
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        ctx.creature_cast_triggered_at_self(target, SPELL_HEIGAN_TELEPORT_PLAYERS);
    }
}

/// The Plague Wave controller (29351 slow / 30114 fast) carried by the central trigger — each tick
/// erupts the next floor quadrant in the back-and-forth sweep. upstream: `PlagueWaveController`.
pub struct PlagueWaveController {
    controller: u32,
}

impl PlagueWaveController {
    /// upstream: the slow (ground, 10s) controller binding (29351).
    #[must_use]
    pub fn slow() -> Self {
        PlagueWaveController {
            controller: SPELL_PLAGUE_WAVE_SLOW,
        }
    }

    /// upstream: the fast (platform, 3s) controller binding (30114).
    #[must_use]
    pub fn fast() -> Self {
        PlagueWaveController {
            controller: SPELL_PLAGUE_WAVE_FAST,
        }
    }
}

impl AuraScript for PlagueWaveController {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // Cycle the quadrants by tick: [0,1,2,3,2,1] repeating. upstream: `spellForTick[(ticks-1)%6]`.
        let tick = ctx.aura_tick_count(self.controller);
        let step =
            usize::try_from(tick.saturating_sub(1)).unwrap_or(0) % HEIGAN_ERUPTION_PATTERN.len();
        let Some(&spell) = HEIGAN_ERUPTION_PATTERN
            .get(step)
            .and_then(|&quadrant| SPELL_HEIGAN_ERUPTION.get(quadrant))
        else {
            return;
        };
        ctx.cast_triggered_at_self(spell);
    }
}

// ── instance_naxxramas (the wing / encounter backbone) ──────────────────────────────────────────
// upstream: naxxramas.cpp. Tracks the 16 encounter slots, stores the bosses that need cross-actor
// lookup (so Thaddius's twins, the Four Horsemen, Gothik's sides, etc. can find each other), and
// coordinates each wing's encounter and exit doors as bosses fall. The central-hub teleporter portal
// unlocks, the wing-clear taunts, and the Sapphiron/Kel'Thuzad/Horsemen dialogues are boss-event
// flavour carried with those scripts; this is the structural state + door + actor backbone.

const NAXX_MAX_ENCOUNTER: usize = 16;

// The slots not already declared by a boss above. upstream: `naxxramas.h` `TYPE_*`.
const TYPE_HEIGAN: u32 = 4;
const TYPE_GOTHIK: u32 = 7;
const TYPE_FOUR_HORSEMEN: u32 = 8;
const TYPE_THADDIUS: u32 = 12;
const TYPE_KELTHUZAD: u32 = 14;

// The bosses the instance remembers for cross-actor lookup. upstream: the `m_npcEntryGuidStore` set.
const NPC_ANUB_REKHAN: u32 = 15_956;
const NPC_FAERLINA: u32 = 15_953;
const NPC_GLUTH_BOSS: u32 = 15_932;
const NPC_THADDIUS: u32 = 15_928;
const NPC_STALAGG: u32 = 15_929;
const NPC_FEUGEN: u32 = 15_930;
const NPC_MOGRAINE: u32 = 16_062;
const NPC_ZELIEK: u32 = 16_063;
const NPC_THANE: u32 = 16_064;
const NPC_BLAUMEUX: u32 = 16_065;
const NPC_GOTHIK: u32 = 16_060;
const NPC_SAPPHIRON: u32 = 15_989;
const NPC_KELTHUZAD: u32 = 15_990;
/// The disembodied Lich King voice that answers Kel'Thuzad's pre-fight banter. upstream:
/// `NPC_THE_LICHKING`.
const NPC_THE_LICHKING: u32 = 16_980;
/// Grand Widow Faerlina's worshippers, posed through her intro. upstream: `NPC_NAXXRAMAS_CULTIST` /
/// `NPC_NAXXRAMAS_ACOLYTE`.
const NPC_NAXXRAMAS_CULTIST: u32 = 15_980;
const NPC_NAXXRAMAS_ACOLYTE: u32 = 15_981;
/// The Dark Channeling the worshippers raise mid-intro. upstream: `SPELL_DARK_CHANNELING`.
const SPELL_DARK_CHANNELING: u32 = 21_157;
/// The area trigger that opens Faerlina's intro. upstream: `AREATRIGGER_FAERLINA_INTRO`.
const AREATRIGGER_FAERLINA_INTRO: u32 = 4_115;
/// The area trigger at the Kel'Thuzad chamber entrance that starts his encounter. upstream:
/// `AREATRIGGER_KELTHUZAD`.
const AREATRIGGER_KELTHUZAD: u32 = 4_112;
/// The trigger on Thaddius's bridge door: crossing it draws his greeting. upstream:
/// `AREATRIGGER_THADDIUS_DOOR`.
const AREATRIGGER_THADDIUS_DOOR: u32 = 4_113;
/// Thaddius's line as the raid steps onto his bridge. upstream: `SAY_THADDIUS_GREET`.
///
/// The upstream constant is a NEGATIVE `script_texts` id (-1533029) handed to `DoBroadcastText`,
/// which rejects anything `<= 0` and logs a script error — so the greeting never actually plays in
/// the reference (see `docs/porting/UPSTREAM_BUGS.md`). We speak it through the `script_texts` path
/// the id genuinely belongs to.
const SAY_THADDIUS_GREET: i32 = -1_533_029;

/// The central teleporter to Frostwyrm Lair (Sapphiron / Kel'Thuzad). The `areatrigger_teleport`
/// DB row does the port; the instance only vetoes it until all four end wings are cleared.
/// upstream: `AREATRIGGER_FROSTWYRM_TELE`.
const AREATRIGGER_FROSTWYRM_TELE: u32 = 4_156;
/// Faerlina's first intro line (`broadcast_text`). upstream: `SAY_FAERLINA_INTRO`.
const SAY_FAERLINA_INTRO: i32 = 12_852;
/// The Faerlina intro's speakerless side-effect markers (worshippers stand, channel, kneel).
/// upstream: `FOLLOWERS_STAND` / `FOLLOWERS_AURA` / `FOLLOWERS_KNEEL`.
const FOLLOWERS_STAND: i32 = 1;
const FOLLOWERS_AURA: i32 = 2;
const FOLLOWERS_KNEEL: i32 = 3;
/// `UNIT_STAND_STATE_KNEEL` (the worshippers' resting pose). upstream: Unit.h. (`STAND_STATE_STAND`
/// is defined with Sapphiron's intro above.)
const STAND_STATE_KNEEL: u8 = 8;
/// The entries the instance keeps a guid for.
const NAXX_STORED_BOSSES: [u32; 13] = [
    NPC_ANUB_REKHAN,
    NPC_FAERLINA,
    NPC_GLUTH_BOSS,
    NPC_THADDIUS,
    NPC_STALAGG,
    NPC_FEUGEN,
    NPC_MOGRAINE,
    NPC_ZELIEK,
    NPC_THANE,
    NPC_BLAUMEUX,
    NPC_GOTHIK,
    NPC_SAPPHIRON,
    NPC_KELTHUZAD,
];

// Encounter / exit doors per wing. upstream: the `GO_*` door entries.
const GO_ARAC_ANUB_DOOR: u32 = 181_126;
const GO_ARAC_ANUB_GATE: u32 = 181_195;
const GO_ARAC_FAER_WEB: u32 = 181_235;
const GO_ARAC_FAER_DOOR: u32 = 181_167;
const GO_ARAC_MAEX_INNER_DOOR: u32 = 181_197;
const GO_ARAC_MAEX_OUTER_DOOR: u32 = 181_209;
const GO_PLAG_NOTH_ENTRY_DOOR: u32 = 181_200;
const GO_PLAG_NOTH_EXIT_DOOR: u32 = 181_201;
const GO_PLAG_HEIG_ENTRY_DOOR: u32 = 181_202;
const GO_PLAG_HEIG_EXIT_HALLWAY: u32 = 181_496;
const GO_PLAG_LOAT_DOOR: u32 = 181_241;
const GO_MILI_GOTH_ENTRY_GATE: u32 = 181_124;
const GO_MILI_GOTH_EXIT_GATE: u32 = 181_125;
const GO_MILI_GOTH_COMBAT_GATE: u32 = 181_170;
const GO_MILI_HORSEMEN_DOOR: u32 = 181_119;
const GO_CONS_PATH_EXIT_DOOR: u32 = 181_123;
const GO_CONS_GLUT_EXIT_DOOR: u32 = 181_120;
const GO_CONS_THAD_DOOR: u32 = 181_121;
const GO_KELTHUZAD_WATERFALL_DOOR: u32 = 181_225;
const GO_KELTHUZAD_EXIT_DOOR: u32 = 181_228;
/// The channel-visual trigger object fired as his encounter opens (and cleared 5 s later).
/// upstream: `GO_KELTHUZAD_TRIGGER` (181444) + `m_despawnKTTriggerTimer`.
const GO_KELTHUZAD_TRIGGER: u32 = 181_444;
/// The four alcove window portals the Guardians of Icecrown pour through. upstream:
/// `GO_KELTHUZAD_WINDOW_1..4` (181402-181405).
const GO_KELTHUZAD_WINDOWS: [u32; 4] = [181_402, 181_403, 181_404, 181_405];
/// How long the channel-visual trigger stays fired. upstream: `m_despawnKTTriggerTimer = 5000`.
const KT_TRIGGER_DESPAWN_MS: u32 = 5_000;
/// The respawn time a wipe hands the channel-visual trigger. upstream: the `TYPE_KELTHUZAD` FAIL
/// arm's `trigger->SetRespawnTime(5)`.
const KT_TRIGGER_RESPAWN_SECS: u32 = 5;
/// How long a wing-end's raised hub portal and the Horsemen's chest stand. upstream:
/// `DoRespawnGameObject(<PORTAL> / GO_CHEST_HORSEMEN_NORM, 30 * MINUTE)`.
const WING_REWARD_SECS: u32 = 30 * 60;

// The wing-end "eye" stalks: each wing's ramp + boss eye pair swings open when its end boss falls
// (and re-derives from the saved slot after a restart). upstream: `GO_*_EYE_RAMP` / `GO_*_EYE_BOSS`.
const GO_ARAC_EYE_RAMP: u32 = 181_212;
const GO_PLAG_EYE_RAMP: u32 = 181_211;
const GO_MILI_EYE_RAMP: u32 = 181_210;
const GO_CONS_EYE_RAMP: u32 = 181_213;
const GO_ARAC_EYE_BOSS: u32 = 181_233;
const GO_PLAG_EYE_BOSS: u32 = 181_231;
const GO_MILI_EYE_BOSS: u32 = 181_230;
const GO_CONS_EYE_BOSS: u32 = 181_232;
// The hub teleporter portals, respawned (30 min upstream) as each wing ends. upstream:
// `GO_*_PORTAL`.
const GO_ARAC_PORTAL: u32 = 181_575;
const GO_PLAG_PORTAL: u32 = 181_577;
const GO_MILI_PORTAL: u32 = 181_578;
const GO_CONS_PORTAL: u32 = 181_576;
/// `GO_FLAG_NO_INTERACT` — the portals spawn with it (template flags 16) and shed it when their
/// wing falls. upstream: SharedDefines.h.
const GO_FLAG_NO_INTERACT: u32 = 0x10;
/// The Four Horsemen's shared loot chest, respawned when the fourth falls — their encounter has no
/// lootable corpse. upstream: `GO_CHEST_HORSEMEN_NORM` (181366).
const GO_CHEST_HORSEMEN_NORM: u32 = 181_366;
/// The Tesla visuals over Stalagg's and Feugen's platforms, switched off (`GO_STATE_READY`) when a
/// restart reloads Thaddius as DONE. upstream: `GO_CONS_NOX_TESLA_FEUGEN` /
/// `GO_CONS_NOX_TESLA_STALAGG`.
const GO_CONS_NOX_TESLA_FEUGEN: u32 = 181_477;
const GO_CONS_NOX_TESLA_STALAGG: u32 = 181_478;
/// Kel'Thuzad's taunts as the raid clears its first/second/third/fourth wing-end boss. upstream:
/// `SAY_KELTHUZAD_TAUNT1..4`.
const SAY_KELTHUZAD_TAUNTS: [u32; 4] = [12_984, 12_985, 12_986, 12_987];
/// The pause between a wing-end kill and Kel'Thuzad's taunt. upstream: `m_tauntTimer = 5000`.
const KT_TAUNT_DELAY_MS: u32 = 5_000;

/// The instance's timed dialogues, as one array the [`DialogueHelper`] jumps into by marker (matching
/// upstream's single `naxxDialogue`). Two segments are wired, each opened by `start()` on its marker
/// (a speakerless lead-in) and ended by a 0-timer line so it cannot bleed into the next:
/// - the **Sapphiron→Kel'Thuzad** pre-fight banter (Kel'Thuzad and the Lich King), played when
///   Sapphiron dies;
/// - the **Four Horsemen** taunt, played when Gothik dies.
///
/// upstream: the `naxxDialogue` array (the Kel'Thuzad/Sapphiron and Four Horsemen segments; the
/// Faerlina-intro segment, with its follower side-effects, is a follow-up).
const NAXX_DIALOGUE: [DialogueStep; 19] = [
    // ── Grand Widow Faerlina intro: she speaks, then her worshippers stand, channel, and kneel
    // (the FOLLOWERS_* steps are speakerless markers whose side-effects pose the worshippers). ──
    DialogueStep {
        text: SAY_FAERLINA_INTRO,
        speaker: NPC_FAERLINA,
        timer_ms: 10_000,
    },
    DialogueStep {
        text: FOLLOWERS_STAND,
        speaker: 0,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: FOLLOWERS_AURA,
        speaker: 0,
        timer_ms: 30_000,
    },
    DialogueStep {
        text: FOLLOWERS_KNEEL,
        speaker: 0,
        timer_ms: 0,
    },
    // ── Sapphiron → Kel'Thuzad banter (broadcast_text). ──
    DialogueStep {
        text: NPC_KELTHUZAD.cast_signed(),
        speaker: 0,
        timer_ms: 10_000,
    },
    DialogueStep {
        text: 12_990,
        speaker: NPC_KELTHUZAD,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: 12_988,
        speaker: NPC_THE_LICHKING,
        timer_ms: 17_000,
    },
    DialogueStep {
        text: 12_991,
        speaker: NPC_KELTHUZAD,
        timer_ms: 6_000,
    },
    DialogueStep {
        text: 12_989,
        speaker: NPC_THE_LICHKING,
        timer_ms: 8_000,
    },
    DialogueStep {
        text: 12_992,
        speaker: NPC_KELTHUZAD,
        timer_ms: 0,
    },
    // ── Four Horsemen taunt (broadcast_text). ──
    DialogueStep {
        text: NPC_THANE.cast_signed(),
        speaker: 0,
        timer_ms: 10_000,
    },
    DialogueStep {
        text: 13_038,
        speaker: NPC_THANE,
        timer_ms: 5_000,
    }, // Korth'azz
    DialogueStep {
        text: 13_101,
        speaker: NPC_ZELIEK,
        timer_ms: 6_000,
    }, // Zeliek
    DialogueStep {
        text: 13_014,
        speaker: NPC_BLAUMEUX,
        timer_ms: 6_000,
    }, // Blaumeux
    DialogueStep {
        text: 13_058,
        speaker: NPC_MOGRAINE,
        timer_ms: 7_000,
    }, // Mograine
    DialogueStep {
        text: 13_015,
        speaker: NPC_BLAUMEUX,
        timer_ms: 6_000,
    },
    DialogueStep {
        text: 13_102,
        speaker: NPC_ZELIEK,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: 13_039,
        speaker: NPC_THANE,
        timer_ms: 7_000,
    },
    DialogueStep {
        text: 13_059,
        speaker: NPC_MOGRAINE,
        timer_ms: 0,
    },
];

/// upstream: `instance_naxxramas` (the backbone). Beyond the per-boss doors it owns the wing-clear
/// choreography (eye stalks, hub portals, the Horsemen chest, Kel'Thuzad's taunts), re-derives every
/// progress door from the restored slots as the objects reload after a restart
/// ([`on_object_create`](MapScript::on_object_create)), and re-summons Sapphiron on player entry
/// when a reload dropped him mid-`SPECIAL` ([`on_player_enter`](MapScript::on_player_enter)).
pub struct InstanceNaxxramas {
    encounter: [u32; NAXX_MAX_ENCOUNTER],
    /// The stored boss guids, by entry. upstream: `m_npcEntryGuidStore`.
    bosses: std::collections::HashMap<u32, ObjectGuid>,
    /// How many of the Four Horsemen have fallen. upstream: `m_horsemenKilled`.
    horsemen_killed: u32,
    /// The timed dialogues (Faerlina intro, Kel'Thuzad banter, Four Horsemen taunt), started by their
    /// triggers. upstream: the instance's `DialogueHelper`.
    dialogue: DialogueHelper,
    /// Grand Widow Faerlina's worshipper guids, posed through her intro. upstream:
    /// `m_faerlinaFollowersList`.
    faerlina_followers: Vec<ObjectGuid>,
    /// Whether her intro has already played. upstream: `isFaerlinaIntroDone`.
    faerlina_intro_done: bool,
    /// Countdown (ms) from the Sapphiron birth animation to his summon; `0` = idle. upstream:
    /// `m_sapphironSpawnTimer`.
    sapphiron_spawn_timer: u32,
    /// Whether Sapphiron's summon effect has been queued this session (the hatch timer or a
    /// post-restart re-entry), so overlapping player entries cannot queue him twice — upstream's
    /// synchronous `GetSingleCreatureFromStorage(NPC_SAPPHIRON, true)` check, restated across our
    /// queued-effect seam (the guid lands in `bosses` only once the summon materialises).
    sapphiron_summoned: bool,
    /// Countdown (ms) from a wing-end kill to Kel'Thuzad's taunt; `0` = idle. upstream:
    /// `m_tauntTimer`.
    taunt_ms: u32,
    /// Gothik's living-side wave adds still standing. upstream: `m_unrelentingSideList`.
    unrelenting_side: Vec<ObjectGuid>,
    /// Gothik's spectral-side adds still standing. upstream: `m_spectralSideList`.
    spectral_side: Vec<ObjectGuid>,
    /// Whether the four Kel'Thuzad windows are swung open (the Guardians' entrance); a FAIL resets
    /// them. upstream: the windows' `DoUseDoorOrButton`/`ResetDoorOrButton` pairing.
    kt_windows_open: bool,
    /// Countdown (ms) until the fired Kel'Thuzad trigger visual is despawned; `0` = idle.
    /// upstream: `m_despawnKTTriggerTimer`.
    kt_trigger_close_ms: u32,
    /// Countdown (ms) to the next three Living Poisons crossing Patchwerk's corridor; `0` = not
    /// armed (the corridor's Naxxramas Trigger has not loaded). upstream: `m_livingPoisonTimer`.
    living_poison_ms: u32,
    pending: Vec<MapEffect>,
}

impl Default for InstanceNaxxramas {
    fn default() -> Self {
        InstanceNaxxramas {
            encounter: [ENCOUNTER_NOT_STARTED; NAXX_MAX_ENCOUNTER],
            bosses: std::collections::HashMap::new(),
            horsemen_killed: 0,
            dialogue: DialogueHelper::new(&NAXX_DIALOGUE),
            faerlina_followers: Vec::new(),
            faerlina_intro_done: false,
            sapphiron_spawn_timer: 0,
            sapphiron_summoned: false,
            taunt_ms: 0,
            unrelenting_side: Vec::new(),
            spectral_side: Vec::new(),
            kt_windows_open: false,
            kt_trigger_close_ms: 0,
            living_poison_ms: 0,
            pending: Vec::new(),
        }
    }
}

impl InstanceNaxxramas {
    /// Sends three Living Poisons across Patchwerk's corridor: each starts at its spot on the north
    /// wall, walks to its partner on the south wall, and is gone 15 s later. upstream:
    /// `trigger->SummonCreature(NPC_LIVING_POISON, livingPoisonPositions[i], TEMPSPAWN_DEAD_DESPAWN)`
    /// + `MovePoint(0, livingPoisonPositions[i + 3])` + `ForcedDespawn(15000)`.
    fn spawn_living_poisons(&mut self) {
        for ((x, y, z, orientation), destination) in
            LIVING_POISON_STARTS.into_iter().zip(LIVING_POISON_ENDS)
        {
            self.pending.push(MapEffect::SummonCreatureMovePoint {
                entry: NPC_LIVING_POISON,
                position: Position {
                    map: NAXXRAMAS_MAP_ID,
                    zone: 0,
                    x,
                    y,
                    z,
                    orientation,
                },
                destination,
                despawn_ms: LIVING_POISON_LIFETIME_MS,
            });
        }
    }

    /// Handles a fired dialogue step: the say (a marker step with no speaker is silent; the lines are
    /// all `broadcast_text`) and any per-step side-effect. upstream: `DoNextDialogueStep`'s
    /// `DoBroadcastText` + `JustDidDialogueStep`.
    fn handle_dialogue_step(&mut self, step: DialogueStep) {
        if step.speaker != 0 {
            #[expect(
                clippy::cast_sign_loss,
                reason = "dialogue line ids are positive broadcast texts"
            )]
            self.pending.push(MapEffect::MonsterBroadcastText {
                entry: step.speaker,
                text_id: step.text as u32,
            });
        }
        // Faerlina-intro markers pose her worshippers. upstream: the `FOLLOWERS_*` cases of
        // `JustDidDialogueStep`.
        match step.text {
            FOLLOWERS_STAND => {
                self.faerlina_intro_done = true;
                let effects: Vec<MapEffect> = self
                    .faerlina_followers
                    .iter()
                    .map(|&guid| MapEffect::SetCreatureStandState {
                        guid,
                        state: STAND_STATE_STAND,
                    })
                    .collect();
                self.pending.extend(effects);
            }
            FOLLOWERS_AURA => {
                let effects: Vec<MapEffect> = self
                    .faerlina_followers
                    .iter()
                    .map(|&guid| MapEffect::CreatureCastSpell {
                        caster: guid,
                        target: guid,
                        spell: SPELL_DARK_CHANNELING,
                    })
                    .collect();
                self.pending.extend(effects);
            }
            FOLLOWERS_KNEEL => {
                let effects: Vec<MapEffect> = self
                    .faerlina_followers
                    .iter()
                    .flat_map(|&guid| {
                        [
                            MapEffect::RemoveCreatureAura {
                                guid,
                                spell: SPELL_DARK_CHANNELING,
                            },
                            MapEffect::SetCreatureStandState {
                                guid,
                                state: STAND_STATE_KNEEL,
                            },
                        ]
                    })
                    .collect();
                self.pending.extend(effects);
            }
            _ => {}
        }
    }
}

impl InstanceNaxxramas {
    fn slot(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
    }

    fn door(&mut self, entry: u32) {
        self.pending.push(MapEffect::UseDoorOrButton(entry));
    }

    /// A wing-end boss fell: swing the wing's eye-stalk pair open, bring its hub teleporter portal
    /// back and make it clickable, and arm Kel'Thuzad's taunt. upstream: the wing-end DONE arms of
    /// `SetData` (`DoUseDoorOrButton(EYE_RAMP/EYE_BOSS)` + `DoRespawnGameObject(<PORTAL>,
    /// 30 * MINUTE)` + `DoToggleGameObjectFlags(<PORTAL>, GO_FLAG_NO_INTERACT, false)` +
    /// `m_tauntTimer = 5000`).
    fn wing_cleared(&mut self, eye_ramp: u32, eye_boss: u32, portal: u32) {
        self.door(eye_ramp);
        self.door(eye_boss);
        self.pending.push(MapEffect::RespawnGameObject {
            entry: portal,
            despawn_secs: WING_REWARD_SECS,
        });
        self.pending.push(MapEffect::SetGameObjectFlag {
            entry: portal,
            flag: GO_FLAG_NO_INTERACT,
            on: false,
        });
        self.taunt_ms = KT_TAUNT_DELAY_MS;
    }

    /// Kel'Thuzad taunts the raid, the line keyed on how many wing-end bosses are DONE — silent
    /// once his own fight is won. upstream: `instance_naxxramas::DoTaunt`.
    fn do_taunt(&mut self) {
        if self.slot(TYPE_KELTHUZAD) == ENCOUNTER_DONE {
            return;
        }
        let wings_cleared = [
            TYPE_MAEXXNA,
            TYPE_LOATHEB,
            TYPE_FOUR_HORSEMEN,
            TYPE_THADDIUS,
        ]
        .into_iter()
        .filter(|&wing| self.slot(wing) == ENCOUNTER_DONE)
        .count();
        let line = wings_cleared
            .checked_sub(1)
            .and_then(|cleared| SAY_KELTHUZAD_TAUNTS.get(cleared));
        if let Some(&text_id) = line {
            self.pending.push(MapEffect::MonsterBroadcastText {
                entry: NPC_KELTHUZAD,
                text_id,
            });
        }
    }

    /// Queues Sapphiron's summon in his frozen pit, once — the `sapphiron_summoned` latch covers
    /// the queued-effect window upstream's synchronous summon does not have. upstream: the
    /// `SummonCreature(NPC_SAPPHIRON, sapphironPositions…, TEMPSPAWN_DEAD_DESPAWN, 0)` calls in
    /// `instance_naxxramas::Update` and `OnPlayerEnter`.
    fn summon_sapphiron(&mut self) {
        self.sapphiron_summoned = true;
        let (x, y, z, orientation) = SAPPHIRON_SPAWN;
        self.pending.push(MapEffect::SummonCreatureAt {
            entry: NPC_SAPPHIRON,
            position: Position {
                map: 533,
                zone: 0,
                x,
                y,
                z,
                orientation,
            },
            // Persistent (manual-despawn) — he stays until killed. upstream:
            // `TEMPSPAWN_DEAD_DESPAWN`.
            despawn_ms: 0,
        });
    }

    /// Thaddius's wing transition: a wipe stands his feigning twins back up; any non-`SPECIAL`
    /// change drives the bridge door. upstream: the `TYPE_THADDIUS` arm of `SetData`.
    fn thaddius_transition(&mut self, value: u32) {
        if value == ENCOUNTER_FAIL {
            // upstream respawns Stalagg & Feugen; we reset them in place via a notify.
            for entry in [NPC_STALAGG, NPC_FEUGEN] {
                if let Some(&guid) = self.bosses.get(&entry) {
                    self.pending.push(MapEffect::NotifyCreature {
                        target: guid,
                        sender: guid,
                        event: EVENT_THADDIUS_RESET,
                    });
                }
            }
        }
        if value != ENCOUNTER_SPECIAL {
            self.door(GO_CONS_THAD_DOOR);
        }
    }

    /// Gothik's gate choreography (the combat/entry/exit gates as the spectral-side event runs).
    /// upstream: the `TYPE_GOTHIK` arm of `SetData`.
    fn gothik_gates(&mut self, was: u32, value: u32) {
        match value {
            ENCOUNTER_IN_PROGRESS => {
                self.door(GO_MILI_GOTH_ENTRY_GATE);
                self.door(GO_MILI_GOTH_COMBAT_GATE);
            }
            ENCOUNTER_SPECIAL => {
                self.door(GO_MILI_GOTH_COMBAT_GATE);
                // The gate is open: every live spectral-side add casts Spectral Side Assault and
                // every living-side add Unrelenting Side Assault ([`GothikSideAssault`]), flinging
                // both armies across it. upstream: the `SPECIAL` arm's loops over
                // `m_spectralSideList` / `m_unrelentingSideList`.
                let assaults: Vec<MapEffect> = self
                    .spectral_side
                    .iter()
                    .map(|&guid| (guid, SPELL_SPECTRAL_ASSAULT))
                    .chain(
                        self.unrelenting_side
                            .iter()
                            .map(|&guid| (guid, SPELL_UNRELENTING_ASSAULT)),
                    )
                    .map(|(guid, spell)| MapEffect::CreatureCastSpell {
                        caster: guid,
                        target: guid,
                        spell,
                    })
                    .collect();
                self.pending.extend(assaults);
            }
            ENCOUNTER_FAIL => {
                if was == ENCOUNTER_IN_PROGRESS {
                    self.door(GO_MILI_GOTH_COMBAT_GATE);
                }
                self.door(GO_MILI_GOTH_ENTRY_GATE);
            }
            ENCOUNTER_DONE => {
                self.door(GO_MILI_GOTH_ENTRY_GATE);
                self.door(GO_MILI_GOTH_EXIT_GATE);
                self.door(GO_MILI_HORSEMEN_DOOR);
                if was == ENCOUNTER_IN_PROGRESS {
                    self.door(GO_MILI_GOTH_COMBAT_GATE);
                }
            }
            _ => {}
        }
    }
}

impl MapScript for InstanceNaxxramas {
    /// Naxxramas walks only the slots up to and including Kel'Thuzad — the tail of the array holds
    /// the bookkeeping slots, not encounters — and then adds Gothik, who spends his gate phase in
    /// `SPECIAL` rather than `IN_PROGRESS`.
    /// upstream: `instance_naxxramas::IsEncounterInProgress`
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter
            .iter()
            .take(TYPE_KELTHUZAD as usize + 1)
            .any(|&slot| slot == ENCOUNTER_IN_PROGRESS)
            || self.encounter.get(TYPE_GOTHIK as usize) == Some(&ENCOUNTER_SPECIAL)
    }

    // A per-slot door/event dispatcher mirroring upstream's `SetData` switch (one arm per wing).
    #[expect(clippy::too_many_lines)]
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_ANUB_REKHAN => {
                self.store(kind, value);
                self.door(GO_ARAC_ANUB_DOOR);
                if value == ENCOUNTER_DONE {
                    self.door(GO_ARAC_ANUB_GATE);
                }
            }
            TYPE_FAERLINA => {
                self.door(GO_ARAC_FAER_WEB);
                if value == ENCOUNTER_DONE {
                    self.door(GO_ARAC_FAER_DOOR);
                    self.door(GO_ARAC_MAEX_OUTER_DOOR);
                }
                self.store(kind, value);
            }
            TYPE_MAEXXNA => {
                self.store(kind, value);
                self.door(GO_ARAC_MAEX_INNER_DOOR);
                // The Arachnid wing is cleared: eye stalks, hub portal, Kel'Thuzad's taunt.
                // upstream: the `TYPE_MAEXXNA` DONE arm.
                if value == ENCOUNTER_DONE {
                    self.wing_cleared(GO_ARAC_EYE_RAMP, GO_ARAC_EYE_BOSS, GO_ARAC_PORTAL);
                }
            }
            TYPE_NOTH => {
                self.store(kind, value);
                self.door(GO_PLAG_NOTH_ENTRY_DOOR);
                if value == ENCOUNTER_DONE {
                    self.door(GO_PLAG_NOTH_EXIT_DOOR);
                    self.door(GO_PLAG_HEIG_ENTRY_DOOR);
                }
            }
            TYPE_HEIGAN => {
                self.store(kind, value);
                // Heigan seals his own entrance 15 s into the fight (DATA_HEIGAN_CLOSE_ENTRANCE);
                // the instance forces it open on a win or wipe — an explicit state, not a toggle, so
                // a reset before the seal cannot shut it. upstream: the `TYPE_HEIGAN` arm's
                // `SetGoState(GO_STATE_ACTIVE)` on DONE / FAIL.
                if value == ENCOUNTER_DONE || value == ENCOUNTER_FAIL {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_PLAG_HEIG_ENTRY_DOOR,
                        open: true,
                    });
                }
                if value == ENCOUNTER_DONE {
                    self.door(GO_PLAG_HEIG_EXIT_HALLWAY);
                }
            }
            DATA_HEIGAN_CLOSE_ENTRANCE => {
                self.pending.push(MapEffect::SetDoorOpen {
                    entry: GO_PLAG_HEIG_ENTRY_DOOR,
                    open: false,
                });
            }
            TYPE_LOATHEB => {
                self.store(kind, value);
                self.door(GO_PLAG_LOAT_DOOR);
                // The Plague wing is cleared. upstream: the `TYPE_LOATHEB` DONE arm.
                if value == ENCOUNTER_DONE {
                    self.wing_cleared(GO_PLAG_EYE_RAMP, GO_PLAG_EYE_BOSS, GO_PLAG_PORTAL);
                }
            }
            TYPE_GOTHIK => {
                let was = self.slot(kind);
                self.store(kind, value);
                self.gothik_gates(was, value);
                // Gothik's death opens the way to the Four Horsemen, who taunt the intruders.
                // upstream: the `TYPE_GOTHIK` DONE case → `StartNextDialogueText(NPC_THANE)`.
                if value == ENCOUNTER_DONE
                    && was != ENCOUNTER_DONE
                    && let Some(step) = self.dialogue.start(NPC_THANE.cast_signed())
                {
                    self.handle_dialogue_step(step);
                }
            }
            TYPE_FOUR_HORSEMEN => {
                if self.slot(kind) == value {
                    return;
                }
                if value == ENCOUNTER_DONE {
                    self.horsemen_killed += 1;
                    if self.horsemen_killed != 4 {
                        return; // the door opens only when all four have fallen.
                    }
                } else if value == ENCOUNTER_FAIL {
                    self.horsemen_killed = 0;
                }
                self.store(kind, value);
                self.door(GO_MILI_HORSEMEN_DOOR);
                // The fourth Horseman: the Military wing-clear choreography plus their shared
                // loot chest — the encounter's whole loot drop. upstream: the
                // `TYPE_FOUR_HORSEMEN` DONE arm's `DoRespawnGameObject(GO_CHEST_HORSEMEN_NORM,
                // 30 * MINUTE)`.
                if value == ENCOUNTER_DONE {
                    self.wing_cleared(GO_MILI_EYE_RAMP, GO_MILI_EYE_BOSS, GO_MILI_PORTAL);
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_CHEST_HORSEMEN_NORM,
                        despawn_secs: WING_REWARD_SECS,
                    });
                }
            }
            TYPE_PATCHWERK => {
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_CONS_PATH_EXIT_DOOR);
                }
            }
            TYPE_GLUTH => {
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_CONS_GLUT_EXIT_DOOR);
                    self.door(GO_CONS_THAD_DOOR);
                }
            }
            TYPE_THADDIUS => {
                if self.slot(kind) == value {
                    return;
                }
                self.store(kind, value);
                self.thaddius_transition(value);
                // The Construct wing is cleared. upstream: the `TYPE_THADDIUS` DONE arm.
                if value == ENCOUNTER_DONE {
                    self.wing_cleared(GO_CONS_EYE_RAMP, GO_CONS_EYE_BOSS, GO_CONS_PORTAL);
                }
            }
            TYPE_SAPPHIRON => {
                let was = self.slot(kind);
                self.store(kind, value);
                if value == ENCOUNTER_SPECIAL {
                    // The birth object was lit: start the hatch countdown that ends in his summon.
                    // upstream: the `TYPE_SAPPHIRON` SPECIAL case → `m_sapphironSpawnTimer = 22000`.
                    self.sapphiron_spawn_timer = SAPPHIRON_SPAWN_DELAY_MS;
                }
                if value == ENCOUNTER_DONE {
                    self.door(GO_KELTHUZAD_WATERFALL_DOOR);
                    // Sapphiron's fall opens the waterfall and starts Kel'Thuzad's pre-fight banter
                    // with the Lich King. upstream: the `TYPE_SAPPHIRON` DONE case →
                    // `StartNextDialogueText(NPC_KELTHUZAD)`.
                    if was != ENCOUNTER_DONE
                        && let Some(step) = self.dialogue.start(NPC_KELTHUZAD.cast_signed())
                    {
                        self.handle_dialogue_step(step);
                    }
                }
            }
            TYPE_KELTHUZAD => {
                let previous = self.slot(kind);
                self.store(kind, value);
                // The exit door toggles on every slot change: sealed as the encounter opens, swung
                // back on FAIL/DONE (our UseDoorOrButton carries upstream's use/reset toggle). A
                // re-asserted value is not a change: his phase-2 aggro re-sets IN_PROGRESS
                // (`BossAI::Aggro` → `SetData`), which upstream's unconditional toggle answers by
                // swinging the sealed door open mid-fight; fixed here, see UPSTREAM_BUGS.md
                // (Kel'Thuzad's second phase reopens his exit door). upstream: the
                // `DoUseDoorOrButton(GO_KELTHUZAD_EXIT_DOOR)` heading the `TYPE_KELTHUZAD` arm.
                if value != previous {
                    self.door(GO_KELTHUZAD_EXIT_DOOR);
                }
                if value == ENCOUNTER_IN_PROGRESS {
                    // The areatrigger opened the encounter: wake Kel'Thuzad's phase-1 channel.
                    // upstream: the IN_PROGRESS arm casting `SPELL_CHANNEL_VISUAL` (29423) on him.
                    if let Some(&kelthuzad) = self.bosses.get(&NPC_KELTHUZAD) {
                        self.pending.push(MapEffect::NotifyCreature {
                            target: kelthuzad,
                            sender: kelthuzad,
                            event: EVENT_KELTHUZAD_CHANNEL,
                        });
                    }
                    // Fire the channel trigger visual and arm its five-second despawn. The
                    // phase-2 IN_PROGRESS re-assert runs this same arm against an object the
                    // despawn already swept — a no-op, exactly as upstream. upstream:
                    // `DoUseDoorOrButton(GO_KELTHUZAD_TRIGGER)` +
                    // `m_despawnKTTriggerTimer = 5 * IN_MILLISECONDS`.
                    self.door(GO_KELTHUZAD_TRIGGER);
                    self.kt_trigger_close_ms = KT_TRIGGER_DESPAWN_MS;
                }
                if value == ENCOUNTER_FAIL {
                    // A wipe brings the despawned trigger visual back fresh (its pending respawn
                    // pulled forward) and swings the four Guardian windows back shut. upstream:
                    // the FAIL arm's `trigger->SetRespawnTime(5)` + `Respawn()` and the window
                    // `ResetDoorOrButton` calls — `m_despawnKTTriggerTimer` is left ticking
                    // there, so ours is too.
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_KELTHUZAD_TRIGGER,
                        despawn_secs: KT_TRIGGER_RESPAWN_SECS,
                    });
                    if self.kt_windows_open {
                        self.kt_windows_open = false;
                        for window in GO_KELTHUZAD_WINDOWS {
                            self.door(window);
                        }
                    }
                }
            }
            // Grobbulus / Razuvious have no door; just record the slot.
            _ => self.store(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn update(&mut self, diff: u32) {
        // Advance whichever timed dialogue is running. upstream: `DialogueUpdate`.
        if let Some(step) = self.dialogue.update(diff) {
            self.handle_dialogue_step(step);
        }
        // Despawn the fired Kel'Thuzad trigger visual after its five seconds — reset first (the
        // engine's `UseDoorOrButton` on a still-activated button runs the reset half), so a
        // wipe's respawn brings it back in its READY pose. upstream: the `m_despawnKTTriggerTimer`
        // branch of `instance_naxxramas::Update` — `ResetDoorOrButton()` +
        // `SetLootState(GO_JUST_DEACTIVATED)` + `SetForcedDespawn()`.
        if self.kt_trigger_close_ms != 0 {
            self.kt_trigger_close_ms = self.kt_trigger_close_ms.saturating_sub(diff);
            if self.kt_trigger_close_ms == 0 {
                self.door(GO_KELTHUZAD_TRIGGER);
                self.pending.push(MapEffect::DespawnGameObject {
                    entry: GO_KELTHUZAD_TRIGGER,
                });
            }
        }
        // The birth animation finished: summon Sapphiron in his pit. upstream: the
        // `m_sapphironSpawnTimer` branch of `instance_naxxramas::Update`.
        if self.sapphiron_spawn_timer != 0 {
            self.sapphiron_spawn_timer = self.sapphiron_spawn_timer.saturating_sub(diff);
            if self.sapphiron_spawn_timer == 0 {
                self.summon_sapphiron();
            }
        }
        // Kel'Thuzad taunts the raid five seconds after a wing-end boss falls. upstream: the
        // `m_tauntTimer` branch of `instance_naxxramas::Update` → `DoTaunt`.
        if self.taunt_ms != 0 {
            self.taunt_ms = self.taunt_ms.saturating_sub(diff);
            if self.taunt_ms == 0 {
                self.do_taunt();
            }
        }
        // "Spawn 3 living poisons every 5 secs and make them cross the corridor and then despawn,
        // for ever and ever". upstream: the `m_livingPoisonTimer` branch of
        // `instance_naxxramas::Update`.
        if self.living_poison_ms != 0 {
            if self.living_poison_ms <= diff {
                self.living_poison_ms = LIVING_POISON_INTERVAL_MS;
                self.spawn_living_poisons();
            } else {
                self.living_poison_ms -= diff;
            }
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        if NAXX_STORED_BOSSES.contains(&entry) {
            self.bosses.insert(entry, guid);
        }
        // The corridor trigger arms the Living Poison stream. upstream: `OnCreatureCreate`'s
        // `NPC_NAXXRAMAS_TRIGGER` arm (`m_livingPoisonTimer = 5000`).
        if entry == NPC_NAXXRAMAS_TRIGGER {
            self.living_poison_ms = LIVING_POISON_INTERVAL_MS;
        }
        // The corridor's poison clouds never enter combat. upstream: `OnCreatureCreate`'s
        // `NPC_TOXIC_TUNNEL` arm (`creature->SetCanEnterCombat(false)`).
        if entry == NPC_TOXIC_TUNNEL {
            self.pending
                .push(MapEffect::SetCreatureCanEnterCombat { guid, can: false });
        }
        // Collect Faerlina's worshippers so her intro can pose them. upstream: the
        // `NPC_NAXXRAMAS_CULTIST` / `_ACOLYTE` arm of `OnCreatureCreate`.
        if entry == NPC_NAXXRAMAS_CULTIST || entry == NPC_NAXXRAMAS_ACOLYTE {
            self.faerlina_followers.push(guid);
        }
        // Track Gothik's two armies for the gate-open assault. upstream: the `NPC_UNREL_*` /
        // `NPC_SPECT_*` arms of `OnCreatureCreate`.
        match entry {
            NPC_UNREL_TRAINEE | NPC_UNREL_DEATH_KNIGHT | NPC_UNREL_RIDER => {
                self.unrelenting_side.push(guid);
            }
            NPC_SPECT_TRAINEE | NPC_SPECT_DEATH_KNIGHT | NPC_SPECT_HORSE | NPC_SPECT_RIDER => {
                self.spectral_side.push(guid);
            }
            // The first Guardian of Icecrown answering the Lich King swings the four alcove
            // windows open. upstream: `boss_kelthuzadAI::HandleLichKingAnswer`'s
            // `DoUseDoorOrButton(GO_KELTHUZAD_WINDOW_1..4)` (here keyed on the Guardians it
            // unleashes, the instance's visible half of that moment).
            NPC_GUARDIAN if !self.kt_windows_open => {
                self.kt_windows_open = true;
                for window in GO_KELTHUZAD_WINDOWS {
                    self.door(window);
                }
            }
            _ => {}
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // Re-derive a progress door/gate/ramp/eye/portal's state from the restored slots as its
        // object (re)loads, so a saved raid finds its cleared wings open after a restart instead
        // of being walled off from its own progress. upstream: `instance_naxxramas::OnObjectCreate`'s
        // per-slot `SetGoState(GO_STATE_ACTIVE)` / `RemoveFlag(GAMEOBJECT_FLAGS, …)` /
        // `SetLootState(GO_JUST_DEACTIVATED)` calls.
        let open = match entry {
            GO_ARAC_ANUB_GATE => self.slot(TYPE_ANUB_REKHAN) == ENCOUNTER_DONE,
            GO_ARAC_FAER_DOOR | GO_ARAC_MAEX_OUTER_DOOR => {
                self.slot(TYPE_FAERLINA) == ENCOUNTER_DONE
            }
            GO_PLAG_NOTH_EXIT_DOOR | GO_PLAG_HEIG_ENTRY_DOOR => {
                self.slot(TYPE_NOTH) == ENCOUNTER_DONE
            }
            GO_PLAG_HEIG_EXIT_HALLWAY => self.slot(TYPE_HEIGAN) == ENCOUNTER_DONE,
            GO_MILI_GOTH_EXIT_GATE | GO_MILI_HORSEMEN_DOOR => {
                self.slot(TYPE_GOTHIK) == ENCOUNTER_DONE
            }
            GO_CONS_PATH_EXIT_DOOR => self.slot(TYPE_PATCHWERK) == ENCOUNTER_DONE,
            GO_CONS_GLUT_EXIT_DOOR | GO_CONS_THAD_DOOR => self.slot(TYPE_GLUTH) == ENCOUNTER_DONE,
            GO_KELTHUZAD_WATERFALL_DOOR => self.slot(TYPE_SAPPHIRON) == ENCOUNTER_DONE,
            GO_ARAC_EYE_RAMP | GO_ARAC_EYE_BOSS => self.slot(TYPE_MAEXXNA) == ENCOUNTER_DONE,
            GO_PLAG_EYE_RAMP | GO_PLAG_EYE_BOSS => self.slot(TYPE_LOATHEB) == ENCOUNTER_DONE,
            GO_MILI_EYE_RAMP | GO_MILI_EYE_BOSS => self.slot(TYPE_FOUR_HORSEMEN) == ENCOUNTER_DONE,
            GO_CONS_EYE_RAMP | GO_CONS_EYE_BOSS => self.slot(TYPE_THADDIUS) == ENCOUNTER_DONE,
            // The spent Tesla visuals switch *off* once Thaddius is beaten. upstream: the
            // `GO_CONS_NOX_TESLA_*` arm's `SetGoState(GO_STATE_READY)`.
            GO_CONS_NOX_TESLA_FEUGEN | GO_CONS_NOX_TESLA_STALAGG => {
                if self.slot(TYPE_THADDIUS) == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::SetDoorOpen { entry, open: false });
                }
                return;
            }
            // A cleared wing's hub portal reloads clickable (it also passes back through here as
            // `wing_cleared`'s respawn re-places it, shedding the template flag again). upstream:
            // the `GO_*_PORTAL` arms' `RemoveFlag(GAMEOBJECT_FLAGS, GO_FLAG_NO_INTERACT)`.
            GO_ARAC_PORTAL | GO_PLAG_PORTAL | GO_MILI_PORTAL | GO_CONS_PORTAL => {
                let wing = match entry {
                    GO_ARAC_PORTAL => TYPE_MAEXXNA,
                    GO_PLAG_PORTAL => TYPE_LOATHEB,
                    GO_MILI_PORTAL => TYPE_FOUR_HORSEMEN,
                    _ => TYPE_THADDIUS,
                };
                if self.slot(wing) == ENCOUNTER_DONE {
                    self.pending.push(MapEffect::SetGameObjectFlag {
                        entry,
                        flag: GO_FLAG_NO_INTERACT,
                        on: false,
                    });
                }
                return;
            }
            // The channel-visual trigger only reloads for a virgin encounter — a started slot
            // sweeps it back off the floor. FAIL is exempt: upstream's `OnObjectCreate` runs once
            // per map session, while this hook also fires as the FAIL arm's own respawn re-places
            // the object — despawning here again would negate that respawn. upstream: the
            // `GO_KELTHUZAD_TRIGGER` arm's `SetLootState(GO_JUST_DEACTIVATED)` when
            // `TYPE_KELTHUZAD != NOT_STARTED`.
            GO_KELTHUZAD_TRIGGER => {
                if !matches!(
                    self.slot(TYPE_KELTHUZAD),
                    ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL
                ) {
                    self.pending.push(MapEffect::DespawnGameObject { entry });
                }
                return;
            }
            _ => return,
        };
        if open {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {
        // Only used to re-summon Sapphiron after a server reload: the lit birth object's SPECIAL
        // is persisted, but the hatched dragon (a temp summon, not a DB spawn) is not — without
        // this the raid loses Sapphiron (and behind him Kel'Thuzad's waterfall door) for the rest
        // of the lockout. A FAIL slot is the same case: it is only written by his evade, after he
        // hatched, and the birth object answers NOT_STARTED alone, so a save holding a wipe would
        // otherwise lose him. Upstream re-summons on SPECIAL only; fixed here, see UPSTREAM_BUGS.md
        // (A reload after a Sapphiron wipe loses Sapphiron). upstream:
        // `instance_naxxramas::OnPlayerEnter`.
        if !matches!(
            self.slot(TYPE_SAPPHIRON),
            ENCOUNTER_SPECIAL | ENCOUNTER_FAIL
        ) {
            return;
        }
        // Already summoned this session, tracked by his spawn hook, or mid-hatch (the 22 s
        // countdown owns the summon). upstream: the `GetSingleCreatureFromStorage(NPC_SAPPHIRON,
        // true)` presence check — which does *not* cover the hatch window; upstream would summon
        // a second Sapphiron for a player entering during those 22 s (see the RC-14 note).
        if self.sapphiron_summoned
            || self.sapphiron_spawn_timer != 0
            || self.bosses.contains_key(&NPC_SAPPHIRON)
        {
            return;
        }
        self.summon_sapphiron();
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // A slain wave add leaves its army (its spectral twin re-enlists through the relay).
        // upstream: the `NPC_UNREL_*` / `NPC_SPECT_*` arms of `OnCreatureDeath`.
        match entry {
            NPC_UNREL_TRAINEE | NPC_UNREL_DEATH_KNIGHT | NPC_UNREL_RIDER => {
                self.unrelenting_side.retain(|&add| add != guid);
            }
            NPC_SPECT_TRAINEE | NPC_SPECT_DEATH_KNIGHT | NPC_SPECT_HORSE | NPC_SPECT_RIDER => {
                self.spectral_side.retain(|&add| add != guid);
            }
            _ => {}
        }
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // upstream: `AreaTrigger_at_naxxramas` — `if (player->IsGameMaster() || !player->IsAlive())
        // return false;`.
        if !player.living_non_gm() {
            return;
        }
        // Crossing into Kel'Thuzad's chamber starts his encounter (the phase-1 add gauntlet),
        // unless it is already running or won — a wipe (FAIL) re-arms it. upstream: the
        // `AREATRIGGER_KELTHUZAD` arm of `DoHandleAreaTrigger`.
        if trigger == AREATRIGGER_KELTHUZAD
            && matches!(
                self.slot(TYPE_KELTHUZAD),
                ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL
            )
        {
            self.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
        }
        // Crossing into Faerlina's chamber opens her intro, once and only before the fight. upstream:
        // the `AREATRIGGER_FAERLINA_INTRO` arm of `CheckConditionCriteriaMeet`/area-trigger handler.
        if trigger == AREATRIGGER_FAERLINA_INTRO
            && self.slot(TYPE_FAERLINA) == ENCOUNTER_NOT_STARTED
            && !self.faerlina_intro_done
            && let Some(step) = self.dialogue.start(SAY_FAERLINA_INTRO)
        {
            self.handle_dialogue_step(step);
        }
        // Stepping onto Thaddius's bridge draws his greeting — once, and only while his encounter is
        // untouched. `SPECIAL` is the spent-greeting marker: the only other consumer is the door
        // choreography, which deliberately leaves the bridge door alone for it (`thaddius_transition`).
        // upstream: the `AREATRIGGER_THADDIUS_DOOR` arm of `DoHandleAreaTrigger`.
        if trigger == AREATRIGGER_THADDIUS_DOOR
            && self.slot(TYPE_THADDIUS) == ENCOUNTER_NOT_STARTED
            && self.bosses.contains_key(&NPC_THADDIUS)
        {
            self.set_data(TYPE_THADDIUS, ENCOUNTER_SPECIAL);
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_THADDIUS,
                text_id: SAY_THADDIUS_GREET,
            });
        }
    }

    fn veto_area_trigger_teleport(&self, trigger: u32) -> bool {
        // The Frostwyrm Lair teleporter stays shut until every end-wing boss is down — Thaddius
        // (Construct), Loatheb (Plague), Maexxna (Arachnid) and the Four Horsemen (Military).
        // upstream: the `AREATRIGGER_FROSTWYRM_TELE` arm of `DoHandleAreaTrigger` returning true.
        trigger == AREATRIGGER_FROSTWYRM_TELE
            && [
                TYPE_THADDIUS,
                TYPE_LOATHEB,
                TYPE_MAEXXNA,
                TYPE_FOUR_HORSEMEN,
            ]
            .iter()
            .any(|&wing| self.slot(wing) != ENCOUNTER_DONE)
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // A boss looks up a sibling by entry (Thaddius's twins, the Horsemen, Gothik's halves).
        // upstream: `GetSingleCreatureFromStorage`.
        self.bosses.get(&kind).copied()
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }

    fn persisted_state(&self) -> Option<Vec<u32>> {
        Some(self.encounter.to_vec())
    }

    fn restore_state(&mut self, slots: &[u32]) {
        for (slot, &value) in self.encounter.iter_mut().zip(slots) {
            // A mid-fight save reloads as a wipe, so trigger-gated encounters (Kel'Thuzad's
            // gauntlet) re-arm after a restart. upstream: `Load`'s IN_PROGRESS → NOT_STARTED pass.
            *slot = if value == ENCOUNTER_IN_PROGRESS {
                ENCOUNTER_NOT_STARTED
            } else {
                value
            };
        }
    }
}

#[cfg(test)]
mod encounter_tests;

#[cfg(test)]
mod tests {
    use super::{
        AREATRIGGER_FAERLINA_INTRO, AREATRIGGER_FROSTWYRM_TELE, AREATRIGGER_KELTHUZAD,
        EVENT_KELTHUZAD_CHANNEL, GO_ARAC_ANUB_DOOR, GO_ARAC_ANUB_GATE, GO_ARAC_EYE_BOSS,
        GO_ARAC_EYE_RAMP, GO_ARAC_FAER_WEB, GO_ARAC_MAEX_INNER_DOOR, GO_ARAC_PORTAL,
        GO_CHEST_HORSEMEN_NORM, GO_CONS_NOX_TESLA_FEUGEN, GO_CONS_PATH_EXIT_DOOR,
        GO_CONS_THAD_DOOR, GO_FLAG_NO_INTERACT, GO_KELTHUZAD_EXIT_DOOR, GO_KELTHUZAD_TRIGGER,
        GO_KELTHUZAD_WINDOWS, GO_MILI_EYE_RAMP, GO_MILI_HORSEMEN_DOOR, GO_MILI_PORTAL,
        GO_PLAG_LOAT_DOOR, GO_PLAG_NOTH_ENTRY_DOOR, InstanceNaxxramas, KT_TAUNT_DELAY_MS,
        KT_TRIGGER_DESPAWN_MS, KelthuzadAi, KtPhase, LOATHEB_ENRAGE_MS, LoathebAi, NPC_FAERLINA,
        NPC_GUARDIAN, NPC_KELTHUZAD, NPC_NAXXRAMAS_ACOLYTE, NPC_NAXXRAMAS_CULTIST, NPC_SAPPHIRON,
        NPC_SPECT_TRAINEE, NPC_THADDIUS, NPC_THANE, NPC_THE_LICHKING, NPC_TOXIC_TUNNEL,
        NPC_UNREL_TRAINEE, NPC_ZELIEK, SAPPHIRON_SPAWN_DELAY_MS, SPELL_DARK_CHANNELING,
        SPELL_SPECTRAL_ASSAULT, SPELL_SUMMON_KNIGHT_PERIODIC, SPELL_SUMMON_MOUNTED_PERIODIC,
        SPELL_SUMMON_TRAINEE_PERIODIC, SPELL_UNRELENTING_ASSAULT, SPELLSET_LOATHEB,
        SPELLSET_LOATHEB_P2, STAND_STATE_STAND, TYPE_ANUB_REKHAN, TYPE_FAERLINA,
        TYPE_FOUR_HORSEMEN, TYPE_GOTHIK, TYPE_KELTHUZAD, TYPE_LOATHEB, TYPE_MAEXXNA, TYPE_NOTH,
        TYPE_PATCHWERK, TYPE_SAPPHIRON, TYPE_THADDIUS, gargoyle_hardens,
    };
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
        ENCOUNTER_SPECIAL, MapEffect, MapScript,
    };

    fn origin() -> Position {
        Position {
            map: 533,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// Loatheb's soft enrage is a COMBAT action: its 5-minute timer runs only while he fights, so a
    /// pull long after he spawned still opens on the slow list (Doom first at 120 s). Counting from
    /// spawn put every real pull on the enrage list from its first second.
    /// upstream: `boss_loatheb.cpp` `AddCombatAction(LOATHEB_SOFT_ENRAGE, 5min)` (combat actions tick
    /// only in combat) + `ExecuteAction` → `SetSpellList(SPELLSET_LOATHEB_P2)`.
    #[tokio::test]
    async fn loathebs_soft_enrage_counts_from_the_pull_not_from_spawn() {
        // Arrange — Loatheb idles for twenty minutes before the raid arrives.
        let mut map = world_core::world::testkit::ScriptHarness::new().with_map_id(533, 1);
        let player = map.spawn_player();
        let loatheb = map.spawn_scripted(16_011, Box::<LoathebAi>::default(), |_| {});
        for _ in 0..(20 * 60 * 2) {
            map.update(loatheb, 500);
        }
        assert_eq!(map.spell_list(loatheb), SPELLSET_LOATHEB, "idle");

        // Act — the pull, then just short of five minutes of fighting.
        map.engage(loatheb, player);
        map.update(loatheb, LOATHEB_ENRAGE_MS - 500);
        assert_eq!(
            map.spell_list(loatheb),
            SPELLSET_LOATHEB,
            "4:59.5 into the fight"
        );
        map.update(loatheb, 500);

        // Assert
        assert_eq!(
            map.spell_list(loatheb),
            SPELLSET_LOATHEB_P2,
            "5:00 into the fight"
        );
    }

    #[test]
    fn a_boss_death_opens_its_exit_door_and_records_the_slot() {
        // Arrange / Act — Patchwerk falls.
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_PATCHWERK, ENCOUNTER_DONE);

        // Assert — the slot is DONE and the Construct-wing exit door opens.
        assert_eq!(naxx.get_data(TYPE_PATCHWERK), ENCOUNTER_DONE);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_CONS_PATH_EXIT_DOOR))
        );
    }

    /// The lock ladder refuses a login into a copy that is mid-boss
    /// (`AREA_LOCKSTATUS_ZONE_IN_COMBAT`), so what counts as "mid-boss" here is load-bearing.
    /// upstream: `instance_naxxramas::IsEncounterInProgress`
    #[test]
    fn naxxramas_counts_an_engaged_boss_and_gothiks_special_phase_as_in_progress() {
        // Arrange / Act / Assert — a fresh wing is quiet.
        let mut naxx = InstanceNaxxramas::default();
        assert!(!naxx.is_encounter_in_progress());

        // An engaged boss is a fight; his death ends it.
        naxx.set_data(TYPE_PATCHWERK, ENCOUNTER_IN_PROGRESS);
        assert!(naxx.is_encounter_in_progress());
        naxx.set_data(TYPE_PATCHWERK, ENCOUNTER_DONE);
        assert!(!naxx.is_encounter_in_progress());

        // Gothik spends his gate phase in SPECIAL rather than IN_PROGRESS, and upstream adds that
        // one slot explicitly — no other boss's SPECIAL counts.
        naxx.set_data(TYPE_GOTHIK, ENCOUNTER_SPECIAL);
        assert!(naxx.is_encounter_in_progress());
        naxx.set_data(TYPE_GOTHIK, ENCOUNTER_DONE);
        assert!(!naxx.is_encounter_in_progress());
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_SPECIAL);
        assert!(!naxx.is_encounter_in_progress());
        let _ = naxx.take_effects();
    }

    #[test]
    fn the_frostwyrm_teleporter_stays_shut_until_all_four_wings_fall() {
        // Arrange — a fresh instance with no wing cleared.
        let mut naxx = InstanceNaxxramas::default();

        // Act + Assert — the port is vetoed with zero, then three, wings down. The single-boss
        // wings clear on one DONE; the Four Horsemen slot only flips on the fourth death.
        assert!(naxx.veto_area_trigger_teleport(AREATRIGGER_FROSTWYRM_TELE));
        naxx.set_data(TYPE_THADDIUS, ENCOUNTER_DONE);
        naxx.set_data(TYPE_LOATHEB, ENCOUNTER_DONE);
        naxx.set_data(TYPE_MAEXXNA, ENCOUNTER_DONE);
        let _ = naxx.take_effects();
        assert!(
            naxx.veto_area_trigger_teleport(AREATRIGGER_FROSTWYRM_TELE),
            "three of four wings is not enough"
        );

        // The Four Horsemen wing opens it — one SetData(DONE) per Horseman, DONE on the fourth.
        for _ in 0..4 {
            naxx.set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);
        }
        let _ = naxx.take_effects();
        assert_eq!(naxx.get_data(TYPE_FOUR_HORSEMEN), ENCOUNTER_DONE);
        assert!(
            !naxx.veto_area_trigger_teleport(AREATRIGGER_FROSTWYRM_TELE),
            "all four wings down opens the teleporter"
        );

        // An unrelated trigger is never vetoed by this hook.
        assert!(!naxx.veto_area_trigger_teleport(AREATRIGGER_KELTHUZAD));
    }

    /// The Toxic Tunnel trigger is barred from combat as it spawns.
    /// upstream: naxxramas.cpp `instance_naxxramas::OnCreatureCreate` (:167-169)
    #[test]
    fn a_toxic_tunnel_cannot_enter_combat() {
        let mut naxx = InstanceNaxxramas::default();
        let tunnel = ObjectGuid::from_raw(703);
        naxx.on_creature_create(NPC_TOXIC_TUNNEL, tunnel, origin());
        assert!(naxx.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureCanEnterCombat { guid, can: false } if *guid == tunnel
        )));
    }

    #[test]
    fn faerlina_area_trigger_poses_her_worshippers_through_the_intro() {
        // Arrange — two worshippers stand in her chamber.
        let mut naxx = InstanceNaxxramas::default();
        let cultist = ObjectGuid::from_raw(701);
        let acolyte = ObjectGuid::from_raw(702);
        naxx.on_creature_create(NPC_NAXXRAMAS_CULTIST, cultist, origin());
        naxx.on_creature_create(NPC_NAXXRAMAS_ACOLYTE, acolyte, origin());

        // Act — a player crosses her intro trigger: she speaks (no follower side-effects yet).
        naxx.on_area_trigger(
            AREATRIGGER_FAERLINA_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(naxx.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::MonsterBroadcastText { entry, .. } if *entry == NPC_FAERLINA
        )));

        // The first marker stands the worshippers up.
        naxx.update(10_000);
        let stand = naxx.take_effects();
        assert_eq!(
            stand
                .iter()
                .filter(|e| matches!(
                    e,
                    MapEffect::SetCreatureStandState { state, .. } if *state == STAND_STATE_STAND
                ))
                .count(),
            2
        );
        // The next marker raises their Dark Channeling.
        naxx.update(3_000);
        assert!(naxx.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::CreatureCastSpell { spell, .. } if *spell == SPELL_DARK_CHANNELING
        )));

        // A repeat trigger is inert now that the intro has played.
        naxx.on_area_trigger(
            AREATRIGGER_FAERLINA_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(naxx.take_effects().is_empty());
    }

    #[test]
    fn sapphirons_death_plays_the_kelthuzad_lichking_banter() {
        // Arrange / Act — Sapphiron falls (the 10 s lead-in marker is silent).
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_SAPPHIRON, ENCOUNTER_DONE);
        assert!(
            !naxx
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::MonsterBroadcastText { .. }))
        );

        // The lead-in elapses → Kel'Thuzad speaks first, the Lich King answers next.
        naxx.update(10_000);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_KELTHUZAD,
                    text_id: 12_990,
                })
        );
        naxx.update(5_000);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_THE_LICHKING,
                    text_id: 12_988,
                })
        );
    }

    #[test]
    fn lighting_the_birth_object_summons_sapphiron_after_the_hatch_delay() {
        // Arrange — the birth object is lit (the GO-use flips the slot to SPECIAL).
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_SAPPHIRON, ENCOUNTER_SPECIAL);
        // No summon yet, and the slot reads SPECIAL.
        assert!(naxx.take_effects().is_empty());
        assert_eq!(naxx.get_data(TYPE_SAPPHIRON), ENCOUNTER_SPECIAL);

        // Act — the hatch animation runs out one tick short, then completes.
        naxx.update(SAPPHIRON_SPAWN_DELAY_MS - 1_000);
        assert!(naxx.take_effects().is_empty(), "no summon before the delay");
        naxx.update(1_000);

        // Assert — Sapphiron materialises in his pit, exactly once.
        let summons: Vec<_> = naxx
            .take_effects()
            .into_iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_SAPPHIRON))
            .collect();
        assert_eq!(
            summons.len(),
            1,
            "Sapphiron is summoned once after the hatch"
        );

        // A later tick does not summon a second copy.
        naxx.update(5_000);
        assert!(
            !naxx
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::SummonCreatureAt { .. }))
        );
    }

    #[test]
    fn gothiks_death_plays_the_four_horsemen_taunt_in_speaker_order() {
        // Arrange / Act — Gothik falls (the 10 s lead-in marker is silent).
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_GOTHIK, ENCOUNTER_DONE);
        let opening = naxx.take_effects();
        assert!(
            !opening
                .iter()
                .any(|e| matches!(e, MapEffect::MonsterBroadcastText { .. }))
        );

        // The lead-in elapses → Thane Korth'azz taunts first.
        naxx.update(10_000);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_THANE,
                    text_id: 13_038,
                })
        );
        // Then Sir Zeliek answers.
        naxx.update(5_000);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_ZELIEK,
                    text_id: 13_101,
                })
        );
    }

    #[test]
    fn the_horsemen_door_opens_only_when_all_four_have_fallen() {
        // Arrange — the FOUR_HORSEMEN slot stays NOT_STARTED until the fourth kill (the counter
        // gates the store), so each DONE report passes the per-slot dedup guard until then.
        let mut naxx = InstanceNaxxramas::default();

        // Act / Assert — the first three deaths do not open the wing door.
        for _ in 0..3 {
            naxx.set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);
        }
        assert!(
            !naxx
                .take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_MILI_HORSEMEN_DOOR))
        );

        // Act — the fourth death.
        naxx.set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);

        // Assert — only now does the Horsemen door open, and the slot reads DONE.
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_MILI_HORSEMEN_DOOR))
        );
        assert_eq!(naxx.get_data(TYPE_FOUR_HORSEMEN), ENCOUNTER_DONE);
    }

    /// The RC-9 gate: crossing the chamber-entrance trigger — and nothing else — starts
    /// Kel'Thuzad's phase-1 gauntlet.
    #[test]
    fn kelthuzads_gauntlet_waits_for_the_chamber_areatrigger() {
        // Arrange — Kel'Thuzad stands in an idle instance.
        let mut naxx = InstanceNaxxramas::default();
        let kelthuzad = ObjectGuid::from_raw(0x15990);
        naxx.on_creature_create(NPC_KELTHUZAD, kelthuzad, origin());
        let is_start = |e: &MapEffect| {
            matches!(
                e,
                MapEffect::NotifyCreature { target, event, .. }
                    if *target == kelthuzad && *event == EVENT_KELTHUZAD_CHANNEL
            )
        };

        // The instance ticking on its own never wakes him.
        naxx.update(60_000);
        assert!(
            !naxx.take_effects().iter().any(is_start),
            "the gauntlet must not start before the areatrigger fires"
        );
        assert_eq!(naxx.get_data(TYPE_KELTHUZAD), ENCOUNTER_NOT_STARTED);

        // Act — a player crosses the chamber entrance.
        naxx.on_area_trigger(
            AREATRIGGER_KELTHUZAD,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — the slot flips IN_PROGRESS and the start notify reaches him.
        assert_eq!(naxx.get_data(TYPE_KELTHUZAD), ENCOUNTER_IN_PROGRESS);
        assert!(
            naxx.take_effects().iter().any(is_start),
            "the areatrigger must start the gauntlet"
        );
    }

    #[test]
    fn a_repeat_kelthuzad_trigger_is_inert_until_a_wipe_rearms_it() {
        // Arrange — the encounter is already running.
        let mut naxx = InstanceNaxxramas::default();
        let kelthuzad = ObjectGuid::from_raw(0x15990);
        naxx.on_creature_create(NPC_KELTHUZAD, kelthuzad, origin());
        naxx.on_area_trigger(
            AREATRIGGER_KELTHUZAD,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        naxx.take_effects();

        // Act / Assert — re-crossing mid-fight does nothing.
        naxx.on_area_trigger(
            AREATRIGGER_KELTHUZAD,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(
            naxx.take_effects().is_empty(),
            "a repeat trigger mid-fight is inert"
        );

        // Act / Assert — after a wipe (FAIL) the trigger starts a fresh attempt.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        naxx.take_effects();
        naxx.on_area_trigger(
            AREATRIGGER_KELTHUZAD,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(
            naxx.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::NotifyCreature { .. })),
            "a wipe re-arms the areatrigger"
        );
        assert_eq!(naxx.get_data(TYPE_KELTHUZAD), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn kelthuzad_ai_latches_the_gauntlet_open_exactly_once() {
        // Arrange — freshly spawned, he idles (nothing free-runs from map load).
        let mut kelthuzad = KelthuzadAi::default();
        assert_eq!(kelthuzad.phase, KtPhase::Idle);

        // Act / Assert — the instance's start notify opens the channel, once.
        assert!(kelthuzad.begin_channel());
        assert_eq!(kelthuzad.phase, KtPhase::Channel);
        assert!(
            !kelthuzad.begin_channel(),
            "a repeat start (the phase-2 aggro re-set) must not restart phase 1"
        );
    }

    #[test]
    fn a_restart_reloads_an_in_progress_slot_as_not_started() {
        // Arrange — a save taken mid-Kel'Thuzad with Sapphiron already down.
        let mut naxx = InstanceNaxxramas::default();
        let slots: Vec<u32> = (0..super::NAXX_MAX_ENCOUNTER)
            .map(|slot| {
                if slot == TYPE_SAPPHIRON as usize {
                    ENCOUNTER_DONE
                } else if slot == TYPE_KELTHUZAD as usize {
                    ENCOUNTER_IN_PROGRESS
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();

        // Act
        naxx.restore_state(&slots);

        // Assert — the mid-fight slot reloads as a wipe (the areatrigger re-arms); DONE persists.
        assert_eq!(naxx.get_data(TYPE_KELTHUZAD), ENCOUNTER_NOT_STARTED);
        assert_eq!(naxx.get_data(TYPE_SAPPHIRON), ENCOUNTER_DONE);
    }

    /// The RC-17 assault: opening Gothik's central gate (SPECIAL) flings every live listed add at
    /// the other side via the two Side Assault casts.
    #[test]
    fn gothiks_gate_open_casts_the_side_assaults_on_both_armies() {
        // Arrange — one living-side and one spectral-side add stand in the room.
        let mut naxx = InstanceNaxxramas::default();
        let unrelenting = ObjectGuid::from_raw(0x0001_6124);
        let spectral = ObjectGuid::from_raw(0x0001_6127);
        naxx.on_creature_create(NPC_UNREL_TRAINEE, unrelenting, origin());
        naxx.on_creature_create(NPC_SPECT_TRAINEE, spectral, origin());
        naxx.take_effects();

        // Act — Gothik throws the central gate open.
        naxx.set_data(TYPE_GOTHIK, ENCOUNTER_SPECIAL);

        // Assert — each army casts its own side's assault.
        let effects = naxx.take_effects();
        assert!(effects.contains(&MapEffect::CreatureCastSpell {
            caster: unrelenting,
            target: unrelenting,
            spell: SPELL_UNRELENTING_ASSAULT,
        }));
        assert!(effects.contains(&MapEffect::CreatureCastSpell {
            caster: spectral,
            target: spectral,
            spell: SPELL_SPECTRAL_ASSAULT,
        }));
    }

    #[test]
    fn a_slain_gothik_add_leaves_the_assault_roster() {
        // Arrange — a living-side add that dies before the gate opens.
        let mut naxx = InstanceNaxxramas::default();
        let unrelenting = ObjectGuid::from_raw(0x0001_6124);
        naxx.on_creature_create(NPC_UNREL_TRAINEE, unrelenting, origin());
        naxx.on_creature_death(NPC_UNREL_TRAINEE, unrelenting);
        naxx.take_effects();

        // Act
        naxx.set_data(TYPE_GOTHIK, ENCOUNTER_SPECIAL);

        // Assert — no assault is queued for the corpse.
        assert!(
            !naxx
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::CreatureCastSpell { .. }))
        );
    }

    /// The RC-19 seal: the exit door toggles on every Kel'Thuzad slot change (sealed as the fight
    /// opens, swung back on FAIL/DONE — the engine's `UseDoorOrButton` carries the use/reset toggle).
    #[test]
    fn kelthuzads_exit_door_toggles_on_every_slot_change() {
        // Arrange
        let mut naxx = InstanceNaxxramas::default();
        let door_toggles = |effects: &[MapEffect]| {
            effects
                .iter()
                .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_KELTHUZAD_EXIT_DOOR)))
                .count()
        };

        // Act / Assert — IN_PROGRESS seals it, FAIL swings it back, DONE opens it after a win.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
        assert_eq!(door_toggles(&naxx.take_effects()), 1, "sealed on pull");
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        assert_eq!(door_toggles(&naxx.take_effects()), 1, "reopened on a wipe");
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
        naxx.take_effects();
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_DONE);
        assert_eq!(door_toggles(&naxx.take_effects()), 1, "reopened on the win");
    }

    /// Kel'Thuzad's phase-2 aggro re-asserts `IN_PROGRESS` (`BossAI::Aggro` → `SetData`) while the
    /// encounter is already `IN_PROGRESS`; the sealed exit door must stay sealed through it. Upstream
    /// toggles the door on every `SetData`, so that re-assert swings the door open mid-fight; fixed
    /// here, see `UPSTREAM_BUGS.md` (Kel'Thuzad's second phase reopens his exit door).
    /// upstream: `instance_naxxramas::SetData`'s `TYPE_KELTHUZAD` arm
    #[test]
    fn kelthuzads_phase_two_aggro_keeps_the_exit_door_sealed() {
        // Arrange — the areatrigger opened the encounter and sealed the door.
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
        naxx.take_effects();

        // Act — his phase-two aggro re-asserts IN_PROGRESS.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert!(
            !naxx
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::UseDoorOrButton(GO_KELTHUZAD_EXIT_DOOR))),
            "the re-asserted IN_PROGRESS must not swing the sealed door"
        );
    }

    /// The RC-19 trigger visual: fired as the encounter opens, despawned five seconds later
    /// (reset first, then the sweep — upstream's `ResetDoorOrButton` + forced despawn), and
    /// brought back fresh by a wipe.
    #[test]
    fn the_kelthuzad_trigger_fires_despawns_after_five_seconds_and_a_wipe_respawns_it() {
        // Arrange
        let mut naxx = InstanceNaxxramas::default();

        // Act — the areatrigger opens the encounter.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_IN_PROGRESS);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_KELTHUZAD_TRIGGER)),
            "fires on the pull"
        );

        // Five seconds on it is reset and swept off the floor, in that order.
        naxx.update(KT_TRIGGER_DESPAWN_MS);
        assert_eq!(
            naxx.take_effects(),
            vec![
                MapEffect::UseDoorOrButton(GO_KELTHUZAD_TRIGGER),
                MapEffect::DespawnGameObject {
                    entry: GO_KELTHUZAD_TRIGGER,
                },
            ],
            "the reset half must precede the despawn"
        );

        // A wipe pulls the despawned trigger's respawn forward.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        assert!(
            naxx.take_effects().contains(&MapEffect::RespawnGameObject {
                entry: GO_KELTHUZAD_TRIGGER,
                despawn_secs: 5,
            }),
            "a wipe respawns the trigger"
        );
    }

    /// The RC-18/RC-19 window choreography: the first Guardian of Icecrown swings the four alcove
    /// windows open, and a wipe swings them back shut exactly once.
    #[test]
    fn the_first_guardian_opens_the_windows_and_a_wipe_shuts_them() {
        // Arrange
        let mut naxx = InstanceNaxxramas::default();
        let window_toggles = |effects: &[MapEffect]| {
            effects
                .iter()
                .filter(|e| {
                    matches!(e, MapEffect::UseDoorOrButton(entry)
                        if GO_KELTHUZAD_WINDOWS.contains(entry))
                })
                .count()
        };

        // Act / Assert — the first Guardian opens all four windows; the second is inert.
        naxx.on_creature_create(NPC_GUARDIAN, ObjectGuid::from_raw(0x0001_6441), origin());
        assert_eq!(window_toggles(&naxx.take_effects()), 4);
        naxx.on_creature_create(NPC_GUARDIAN, ObjectGuid::from_raw(0x0001_6442), origin());
        assert_eq!(window_toggles(&naxx.take_effects()), 0);

        // A wipe shuts all four; a second wipe (windows already shut) leaves them alone.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        assert_eq!(window_toggles(&naxx.take_effects()), 4);
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        assert_eq!(window_toggles(&naxx.take_effects()), 0);
    }

    #[test]
    fn stored_bosses_are_found_by_entry() {
        // Arrange
        let mut naxx = InstanceNaxxramas::default();
        let thaddius = ObjectGuid::from_raw(0x4242);

        // Act
        naxx.on_creature_create(NPC_THADDIUS, thaddius, origin());

        // Assert — a sibling boss can look Thaddius up.
        assert_eq!(naxx.select_guid(NPC_THADDIUS), Some(thaddius));
        assert_eq!(naxx.select_guid(TYPE_THADDIUS), None);
    }

    /// The RC-11 wing-clear choreography: a wing-end kill opens the eye stalks, brings the hub
    /// portal back clickable, and Kel'Thuzad taunts five seconds later.
    #[test]
    fn a_wing_end_kill_opens_the_eyes_respawns_the_portal_and_taunts() {
        // Arrange / Act — Maexxna falls.
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_MAEXXNA, ENCOUNTER_DONE);

        // Assert — her eye-stalk pair swings open and the Arachnid hub portal returns, shedding
        // its template `GO_FLAG_NO_INTERACT`.
        let effects = naxx.take_effects();
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_ARAC_EYE_RAMP)));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_ARAC_EYE_BOSS)));
        assert!(effects.contains(&MapEffect::RespawnGameObject {
            entry: GO_ARAC_PORTAL,
            despawn_secs: 30 * 60,
        }));
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_ARAC_PORTAL,
            flag: GO_FLAG_NO_INTERACT,
            on: false,
        }));

        // Five seconds on, Kel'Thuzad taunts with the one-wing line.
        naxx.update(KT_TAUNT_DELAY_MS);
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_KELTHUZAD,
                    text_id: 12_984,
                })
        );
    }

    /// The RC-11 taunt scaling: the line tracks the cleared-wing count, and goes silent once
    /// Kel'Thuzad himself is beaten.
    #[test]
    fn kelthuzads_taunt_scales_with_cleared_wings_and_stops_once_he_is_done() {
        // Arrange — one wing already down, its taunt drained.
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_MAEXXNA, ENCOUNTER_DONE);
        naxx.update(KT_TAUNT_DELAY_MS);
        naxx.take_effects();

        // Act — the second wing-end falls.
        naxx.set_data(TYPE_LOATHEB, ENCOUNTER_DONE);
        naxx.take_effects();
        naxx.update(KT_TAUNT_DELAY_MS);

        // Assert — the two-wings line.
        assert!(
            naxx.take_effects()
                .contains(&MapEffect::MonsterBroadcastText {
                    entry: NPC_KELTHUZAD,
                    text_id: 12_985,
                })
        );

        // With Kel'Thuzad himself DONE a later wing-end taunt stays silent.
        naxx.set_data(TYPE_KELTHUZAD, ENCOUNTER_DONE);
        naxx.set_data(TYPE_THADDIUS, ENCOUNTER_DONE);
        naxx.take_effects();
        naxx.update(KT_TAUNT_DELAY_MS);
        assert!(!naxx.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::MonsterBroadcastText { entry, .. } if *entry == NPC_KELTHUZAD
        )));
    }

    /// The RC-11 chest: only the fourth Horseman's fall spawns their shared loot chest (with the
    /// rest of the Military wing-clear choreography).
    #[test]
    fn the_fourth_horseman_respawns_the_loot_chest() {
        // Arrange — three Horsemen down.
        let mut naxx = InstanceNaxxramas::default();
        for _ in 0..3 {
            naxx.set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);
        }
        assert!(
            !naxx
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::RespawnGameObject { .. })),
            "no chest before the fourth kill"
        );

        // Act — the fourth falls.
        naxx.set_data(TYPE_FOUR_HORSEMEN, ENCOUNTER_DONE);

        // Assert — the chest returns alongside the wing's eyes and portal.
        let effects = naxx.take_effects();
        assert!(effects.contains(&MapEffect::RespawnGameObject {
            entry: GO_CHEST_HORSEMEN_NORM,
            despawn_secs: 30 * 60,
        }));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_MILI_EYE_RAMP)));
        assert!(effects.contains(&MapEffect::RespawnGameObject {
            entry: GO_MILI_PORTAL,
            despawn_secs: 30 * 60,
        }));
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_MILI_PORTAL,
            flag: GO_FLAG_NO_INTERACT,
            on: false,
        }));
    }

    /// Thaddius' door shuts on the pull and opens again on a kill or a wipe — but is left alone
    /// for the mid-encounter SPECIAL.
    ///
    /// Written while investigating in-game report 86 ("the door to Thaddius does not close when the
    /// encounter starts"). It does NOT fix that report: the toggle was already present and correct,
    /// inside `thaddius_transition`, with upstream's guard. This pins it so the behaviour cannot
    /// regress unnoticed while the real cause is chased elsewhere — the script layer is now ruled
    /// out with a test rather than by reading.
    ///
    /// SPECIAL is the Stalagg/Feugen stage flipping into Thaddius waking, which happens DURING the
    /// fight — toggling there would swing the door open mid-encounter, which is why upstream guards
    /// it.
    ///
    /// upstream: naxxramas.cpp `case TYPE_THADDIUS` —
    /// `if (data != SPECIAL) DoUseDoorOrButton(GO_CONS_THAD_DOOR, data);` (:623-624)
    #[test]
    fn the_thaddius_door_toggles_on_every_state_except_the_mid_fight_special() {
        let toggles = |value: u32| {
            let mut naxx = InstanceNaxxramas::default();
            naxx.set_data(TYPE_THADDIUS, value);
            naxx.take_effects()
                .iter()
                .filter(|effect| matches!(effect, MapEffect::UseDoorOrButton(e) if *e == GO_CONS_THAD_DOOR))
                .count()
        };

        assert_eq!(toggles(ENCOUNTER_IN_PROGRESS), 1, "the pull seals the room");
        assert_eq!(toggles(ENCOUNTER_DONE), 1, "a kill opens it again");
        assert_eq!(toggles(ENCOUNTER_FAIL), 1, "a wipe opens it again");
        assert_eq!(
            toggles(ENCOUNTER_SPECIAL),
            0,
            "the mid-fight Stalagg/Feugen transition must not touch the door"
        );
    }

    /// The RC-13 restart path: doors re-derive from the restored slots as their objects reload.
    #[test]
    fn restored_slots_rederive_the_doors_on_object_create() {
        // Arrange — a lockout saved with Anub'Rekhan, Maexxna, and Thaddius down.
        let mut naxx = InstanceNaxxramas::default();
        let done = [
            TYPE_ANUB_REKHAN as usize,
            TYPE_MAEXXNA as usize,
            TYPE_THADDIUS as usize,
        ];
        let slots: Vec<u32> = (0..super::NAXX_MAX_ENCOUNTER)
            .map(|slot| {
                if done.contains(&slot) {
                    ENCOUNTER_DONE
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();
        naxx.restore_state(&slots);

        // Act — the map places its objects.
        naxx.on_object_create(GO_ARAC_ANUB_GATE, ObjectGuid::from_raw(1));
        naxx.on_object_create(GO_ARAC_EYE_RAMP, ObjectGuid::from_raw(2));
        naxx.on_object_create(GO_MILI_HORSEMEN_DOOR, ObjectGuid::from_raw(3));
        naxx.on_object_create(GO_CONS_NOX_TESLA_FEUGEN, ObjectGuid::from_raw(4));
        naxx.on_object_create(GO_ARAC_PORTAL, ObjectGuid::from_raw(5));
        naxx.on_object_create(GO_MILI_PORTAL, ObjectGuid::from_raw(6));

        // Assert — the cleared wings' objects open, the unbeaten wing's door stays put, and the
        // spent Tesla visual switches off.
        let effects = naxx.take_effects();
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_ARAC_ANUB_GATE,
            open: true,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_ARAC_EYE_RAMP,
            open: true,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_CONS_NOX_TESLA_FEUGEN,
            open: false,
        }));
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                MapEffect::SetDoorOpen { entry, .. } if *entry == GO_MILI_HORSEMEN_DOOR
            )),
            "Gothik is unbeaten — the Horsemen door must stay shut"
        );
        // The cleared Arachnid wing's portal sheds its NO_INTERACT; the unbeaten Military
        // wing's keeps it.
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_ARAC_PORTAL,
            flag: GO_FLAG_NO_INTERACT,
            on: false,
        }));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::SetGameObjectFlag { entry, .. } if *entry == GO_MILI_PORTAL)),
            "the Horsemen are unbeaten — their portal must stay non-interactive"
        );
    }

    /// The RC-13 restart path for the channel-visual trigger: a started Kel'Thuzad slot sweeps
    /// the reloading object; a virgin slot — or the FAIL arm's own respawn passing back through
    /// the hook — leaves it standing.
    #[test]
    fn a_started_kelthuzad_slot_sweeps_the_reloading_trigger() {
        // Arrange — a lockout saved with Kel'Thuzad down.
        let mut naxx = InstanceNaxxramas::default();
        let slots: Vec<u32> = (0..super::NAXX_MAX_ENCOUNTER)
            .map(|slot| {
                if slot == TYPE_KELTHUZAD as usize {
                    ENCOUNTER_DONE
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();
        naxx.restore_state(&slots);

        // Act — the map places the trigger.
        naxx.on_object_create(GO_KELTHUZAD_TRIGGER, ObjectGuid::from_raw(1));

        // Assert — it is swept; a virgin lockout's is not, and neither is the wipe respawn's.
        assert!(naxx.take_effects().contains(&MapEffect::DespawnGameObject {
            entry: GO_KELTHUZAD_TRIGGER,
        }));
        let mut fresh = InstanceNaxxramas::default();
        fresh.on_object_create(GO_KELTHUZAD_TRIGGER, ObjectGuid::from_raw(2));
        assert!(fresh.take_effects().is_empty());
        fresh.set_data(TYPE_KELTHUZAD, ENCOUNTER_FAIL);
        fresh.take_effects();
        fresh.on_object_create(GO_KELTHUZAD_TRIGGER, ObjectGuid::from_raw(2));
        assert!(
            fresh.take_effects().is_empty(),
            "the FAIL respawn must not be negated as it re-places the object"
        );
    }

    /// The RC-14 restart path: a lit birth object (SPECIAL) with no Sapphiron re-summons him when
    /// a player enters after the reload — exactly once.
    #[test]
    fn a_restored_special_slot_resummons_sapphiron_on_player_enter() {
        // Arrange — a reload mid-lockout with the birth object already lit.
        let mut naxx = InstanceNaxxramas::default();
        let slots: Vec<u32> = (0..super::NAXX_MAX_ENCOUNTER)
            .map(|slot| {
                if slot == TYPE_SAPPHIRON as usize {
                    ENCOUNTER_SPECIAL
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();
        naxx.restore_state(&slots);
        assert!(
            naxx.take_effects().is_empty(),
            "the restore alone summons nothing"
        );

        // Act — the first raider zones in.
        naxx.on_player_enter(ObjectGuid::from_raw(0xF00D), &|_| 0);

        // Assert — Sapphiron returns to his pit; the next raider does not double him.
        assert!(naxx.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_SAPPHIRON
        )));
        naxx.on_player_enter(ObjectGuid::from_raw(0xF00E), &|_| 0);
        assert!(
            naxx.take_effects().is_empty(),
            "a second enter must not queue a second Sapphiron"
        );
    }

    /// A reload after a Sapphiron wipe brings him back too. `FAIL` is only ever written after he
    /// has hatched (his evade), and the birth object answers only `NOT_STARTED`, so a persisted
    /// `FAIL` is a hatched dragon the reload dropped. Upstream re-summons on `SPECIAL` alone and
    /// loses him for the lockout on this path; fixed here, see `UPSTREAM_BUGS.md` (A reload after a
    /// Sapphiron wipe loses Sapphiron).
    /// upstream: `instance_naxxramas::OnPlayerEnter` (`if (GetData(TYPE_SAPPHIRON) != SPECIAL)`)
    #[test]
    fn a_restored_failed_slot_resummons_sapphiron_on_player_enter() {
        // Arrange — a reload whose save holds the wipe.
        let mut naxx = InstanceNaxxramas::default();
        let slots: Vec<u32> = (0..super::NAXX_MAX_ENCOUNTER)
            .map(|slot| {
                if slot == TYPE_SAPPHIRON as usize {
                    ENCOUNTER_FAIL
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();
        naxx.restore_state(&slots);
        let _ = naxx.take_effects();

        // Act
        naxx.on_player_enter(ObjectGuid::from_raw(0xF00D), &|_| 0);

        // Assert
        assert!(
            naxx.take_effects().iter().any(|e| matches!(
                e,
                MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_SAPPHIRON
            )),
            "a wiped-on Sapphiron must return after a reload"
        );
    }

    /// The RC-14 in-session guards: an entry during the 22 s hatch, or with Sapphiron already
    /// summoned, queues nothing.
    #[test]
    fn a_player_entering_mid_hatch_or_with_sapphiron_up_summons_nothing() {
        // Arrange — the birth object was just lit this session (the hatch is counting down).
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_SAPPHIRON, ENCOUNTER_SPECIAL);
        naxx.take_effects();

        // Act / Assert — an entry mid-hatch queues nothing extra.
        naxx.on_player_enter(ObjectGuid::from_raw(1), &|_| 0);
        assert!(
            naxx.take_effects().is_empty(),
            "the hatch countdown already owns the summon"
        );

        // The hatch completes and he spawns, once; a later entry stays inert.
        naxx.update(SAPPHIRON_SPAWN_DELAY_MS);
        assert_eq!(
            naxx.take_effects()
                .iter()
                .filter(|e| matches!(e, MapEffect::SummonCreatureAt { .. }))
                .count(),
            1
        );
        naxx.on_creature_create(NPC_SAPPHIRON, ObjectGuid::from_raw(2), origin());
        naxx.on_player_enter(ObjectGuid::from_raw(3), &|_| 0);
        assert!(naxx.take_effects().is_empty());
    }

    /// #72: a wipe must reopen Noth's entry door. The instance latches the seal on the pull
    /// (`IN_PROGRESS`) and reopens on FAIL; a `NothAi::on_evade` that skips the FAIL leaves the
    /// Plague wing sealed and desyncs the latch so the eventual death toggle would slam it shut.
    #[test]
    fn noth_wipe_reopens_his_sealed_entry_door() {
        // Arrange / Act — Noth is pulled, then the raid wipes.
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_NOTH, ENCOUNTER_IN_PROGRESS);
        naxx.set_data(TYPE_NOTH, ENCOUNTER_FAIL);

        // Assert — his entry door (GO 181200) toggled twice: sealed on the pull, reopened on the wipe.
        let toggles = naxx
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_PLAG_NOTH_ENTRY_DOOR)))
            .count();
        assert_eq!(
            toggles, 2,
            "pull seals then the wipe reopens Noth's entry door"
        );
        assert_eq!(naxx.get_data(TYPE_NOTH), ENCOUNTER_FAIL);
    }

    /// #68b: a wipe must reopen Grand Widow Faerlina's web (GO 181235) — sealed on the pull, reopened
    /// on FAIL.
    #[test]
    fn faerlina_wipe_reopens_her_web() {
        // Arrange / Act
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_FAERLINA, ENCOUNTER_IN_PROGRESS);
        naxx.set_data(TYPE_FAERLINA, ENCOUNTER_FAIL);

        // Assert
        let toggles = naxx
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_ARAC_FAER_WEB)))
            .count();
        assert_eq!(
            toggles, 2,
            "pull seals then the wipe reopens Faerlina's web"
        );
    }

    /// #68a/#68b: a wipe keeps Anub'Rekhan's door latch honest — sealed on the pull, reopened on FAIL.
    #[test]
    fn anubrekhan_wipe_reopens_his_door() {
        // Arrange / Act
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_ANUB_REKHAN, ENCOUNTER_IN_PROGRESS);
        naxx.set_data(TYPE_ANUB_REKHAN, ENCOUNTER_FAIL);

        // Assert
        let toggles = naxx
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_ARAC_ANUB_DOOR)))
            .count();
        assert_eq!(
            toggles, 2,
            "pull seals then the wipe reopens Anub'Rekhan's door"
        );
    }

    /// #68b: a wipe must reopen Loatheb's door (GO 181241) — sealed on the pull, reopened on FAIL.
    #[test]
    fn loatheb_wipe_reopens_his_door() {
        // Arrange / Act
        let mut naxx = InstanceNaxxramas::default();
        naxx.set_data(TYPE_LOATHEB, ENCOUNTER_IN_PROGRESS);
        naxx.set_data(TYPE_LOATHEB, ENCOUNTER_FAIL);

        // Assert
        let toggles = naxx
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_PLAG_LOAT_DOOR)))
            .count();
        assert_eq!(
            toggles, 2,
            "pull seals then the wipe reopens Loatheb's door"
        );
    }

    /// #69 verify: Maexxna's inner door (GO 181197) swings on *every* state change — sealed on the
    /// pull, reopened on the wipe, resealed on the re-pull, opened on death. `MaexxnaAi::on_evade`
    /// already emits FAIL, so this documents the full pull/wipe/re-pull/death toggle chain.
    #[test]
    fn maexxna_inner_door_toggles_on_every_state_change() {
        // Arrange / Act
        let mut naxx = InstanceNaxxramas::default();
        for state in [
            ENCOUNTER_IN_PROGRESS,
            ENCOUNTER_FAIL,
            ENCOUNTER_IN_PROGRESS,
            ENCOUNTER_DONE,
        ] {
            naxx.set_data(TYPE_MAEXXNA, state);
        }

        // Assert — four state changes, four door toggles.
        let toggles = naxx
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(GO_ARAC_MAEX_INNER_DOOR)))
            .count();
        assert_eq!(
            toggles, 4,
            "the inner web door toggles on each of the four state changes"
        );
        assert_eq!(naxx.get_data(TYPE_MAEXXNA), ENCOUNTER_DONE);
    }

    /// #71: Gothik's three summon periodics must each carry an `AuraScript` — without one nothing
    /// consumes the ticks, so the living-side waves never spawn and the spectral relay never fires.
    #[test]
    fn gothik_summon_periodics_are_bound_to_spawn_the_waves() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — trainee (28007), death knight (28009), rider (28011) all resolve.
        for spell in [
            SPELL_SUMMON_TRAINEE_PERIODIC,
            SPELL_SUMMON_KNIGHT_PERIODIC,
            SPELL_SUMMON_MOUNTED_PERIODIC,
        ] {
            assert!(
                registry.aura_script(spell).is_some(),
                "Gothik summon periodic {spell} must summon its living-side wave add"
            );
        }
    }

    /// A Stoneskin Gargoyle hardens strictly BELOW 30% — one held on exactly 30% of its pool has not
    /// cast Stoneskin. upstream: `npc_stoneskin_gargoyleAI::UpdateAI`'s
    /// `m_creature->GetHealthPercent() < 30.0f`.
    #[test]
    fn stoneskin_gargoyle_hardens_strictly_below_thirty_percent() {
        // A 1000 hp gargoyle: 300 hp is exactly the threshold, 299 is under it.
        let pct = |hp: f32| hp / 1000.0;
        assert!(!gargoyle_hardens(pct(1000.0)));
        assert!(!gargoyle_hardens(pct(301.0)));
        assert!(
            !gargoyle_hardens(pct(300.0)),
            "on exactly 30% upstream's `< 30.0f` is false — no Stoneskin, no noise"
        );
        assert!(gargoyle_hardens(pct(299.0)));
    }
}
