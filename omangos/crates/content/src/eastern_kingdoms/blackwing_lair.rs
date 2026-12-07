//! Blackwing Lair boss scripts (the C++ `blackwing_lair/` tree).
//!
//! Ports the three chromatic drakes that guard the Vael → Broodlord stretch. All three share a
//! base kit ([`DrakeCommon`]): Shadow Flame, Wing Buffet (which drops 50% of the threat of every
//! target it hits), and Thrash — over which each layers one signature ability:
//! - **Firemaw** (`boss_firemaw`): Flame Buffet.
//! - **Ebonroc** (`boss_ebonroc`): Shadow of Ebonroc (a heal-leech on the tank).
//! - **Flamegor** (`boss_flamegor`): Frenzy.
//!
//! Each reports its encounter slot via `map_set_data`, which routes to [`InstanceBlackwingLair`]'s
//! `set_data` (encounter state + wing doors), including `FAIL` when it evades home.
//!
//! Also ports **Broodlord Lashlayer** (`boss_broodlord`), the warrior gatekeeper past the drakes:
//! Cleave, Knock Away, Blast Wave, Mortal Strike.
//!
//! And **Chromaggus** (`boss_chromaggus`): the two-headed dog whose two breath weapons are rolled
//! once per lockout (one of five "left" breaths + one of five "right"), alongside his Elemental
//! Shield (with the Shimmer emote), Brood Affliction, Frenzy, and the sub-20% Enrage.
//! (Elemental Shield + Brood Affliction are dummy spells whose scripts are an upstream TODO; we cast
//! them as upstream does.)
//!
//! Chromaggus's breath pair and Nefarian's two drakonid tunnels are both **fixed for the lockout**,
//! not re-rolled per pull: [`DragondogBreathSelection`] (23195) and [`NefarianTunnelSelection`]
//! (23343) roll two distinct choices and report each through a `SEND_EVENT` sub-spell, which
//! [`WeeklyChromaticSelection`] pins on instance slots 9-12 — and only while they are still
//! `NOT_STARTED`, so the first roll is the one the raid lives with. Those slots ride the instance's
//! normal `persisted_state`, so the choice also survives a restart within the lockout.
//!
//! And **Vaelastrasz the Corrupt** (`boss_vaelastrasz`): the first player up the stairs (area
//! trigger 3626) plays the corruption intro — Lord Victor Nefarius appears at the throne,
//! corrupts him with dark magic, and vanishes. He then lies wounded at 30% health until a player
//! speaks with him; after his three-line plea he turns hostile and fights — Burning Adrenaline
//! (the tank + a mana-user), Flame Breath, Fire Nova, Cleave, Tail Sweep — having first gifted the
//! raid Essence of the Red. Accepting his quest 8730 "Nefarius's Corruption" starts the instance's
//! 5-hour Scepter of the Shifting Sands clock.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackwing_lair/`
//! [`boss_firemaw`], [`boss_ebonroc`], [`boss_flamegor`], [`boss_broodlord_lashlayer`],
//! [`boss_chromaggus`], [`boss_vaelastrasz`].

use std::collections::HashSet;

use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerPlayer, AuraScript, CreatureScript, DO_RESPAWN_GAMEOBJECT_DEFAULT_SECS,
    ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, EventScript, GoUseScript, GossipRowId, MapEffect, MapScript, SpellScript,
    go_loot_state, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{
    EventCtx, ScriptCtx, TEMPFACTION_RESTORE_REACH_HOME, TEMPFACTION_RESTORE_RESPAWN, TempSpawn,
};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: the shared `SPELL_*` of the three drakes.
const SPELL_SHADOW_FLAME: u32 = 22_539;
const SPELL_WING_BUFFET: u32 = 23_339;
const SPELL_THRASH: u32 = 3_391;

/// The encounter slots. upstream: `blackwing_lair.h` `TYPE_*`.
const TYPE_FIREMAW: u32 = 3;
const TYPE_EBONROC: u32 = 4;
const TYPE_FLAMEGOR: u32 = 5;

/// Wing Buffet wipes half the threat of everyone it strikes. Shared by all three drakes via their
/// `spell_hit_target` hook. upstream: the identical `SpellHitTarget` → `modifyThreatPercent(-50)`.
fn wing_buffet_threat_drop(ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
    if spell == SPELL_WING_BUFFET {
        ctx.modify_threat_pct(target, -50);
    }
}

/// The shared drake kit. upstream: the common body of `boss_firemawAI` / `boss_ebonrocAI` /
/// `boss_flamegorAI`.
#[expect(clippy::struct_field_names)]
struct DrakeCommon {
    shadow_flame_ms: u32,
    wing_buffet_ms: u32,
    thrash_ms: u32,
}

impl DrakeCommon {
    fn new() -> Self {
        DrakeCommon {
            shadow_flame_ms: 18_000,
            wing_buffet_ms: 30_000,
            thrash_ms: 6_000,
        }
    }

    /// The shared timed abilities. upstream: the common `ExecuteAction` cases.
    fn tick(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let me = ctx.me();
        // Shadow Flame (a frontal cone breath).
        if self.shadow_flame_ms <= diff {
            if ctx.cast(me, SPELL_SHADOW_FLAME) {
                self.shadow_flame_ms = urand(15_000, 18_000);
            }
        } else {
            self.shadow_flame_ms -= diff;
        }
        // Wing Buffet (knockback + the threat drop handled in `spell_hit_target`).
        if self.wing_buffet_ms <= diff {
            if ctx.cast(me, SPELL_WING_BUFFET) {
                self.wing_buffet_ms = urand(30_000, 35_000);
            }
        } else {
            self.wing_buffet_ms -= diff;
        }
        // Thrash (an extra-attack proc-buff).
        if self.thrash_ms <= diff {
            if ctx.cast(me, SPELL_THRASH) {
                self.thrash_ms = urand(2_000, 6_000);
            }
        } else {
            self.thrash_ms -= diff;
        }
    }
}

/// upstream: `boss_firemawAI` — adds Flame Buffet.
const SPELL_FLAME_BUFFET: u32 = 23_341;

/// upstream: `boss_firemawAI`.
pub struct FiremawAi {
    common: DrakeCommon,
    flame_buffet_ms: u32,
}

impl Default for FiremawAi {
    fn default() -> Self {
        FiremawAi {
            common: DrakeCommon::new(),
            flame_buffet_ms: 5_000,
        }
    }
}

impl CreatureScript for FiremawAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = FiremawAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_FIREMAW, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_FIREMAW, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_FIREMAW, ENCOUNTER_FAIL);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        wing_buffet_threat_drop(ctx, target, spell);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Flame Buffet (stacking fire damage on the tank-facing players).
        if self.flame_buffet_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_FLAME_BUFFET) {
                self.flame_buffet_ms = 5_000;
            }
        } else {
            self.flame_buffet_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: `boss_ebonrocAI` — adds Shadow of Ebonroc (a heal-leech debuff on the tank).
const SPELL_SHADOW_OF_EBONROC: u32 = 23_340;

/// upstream: `boss_ebonrocAI`.
pub struct EbonrocAi {
    common: DrakeCommon,
    shadow_of_ebonroc_ms: u32,
}

impl Default for EbonrocAi {
    fn default() -> Self {
        EbonrocAi {
            common: DrakeCommon::new(),
            shadow_of_ebonroc_ms: 45_000,
        }
    }
}

impl CreatureScript for EbonrocAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = EbonrocAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_EBONROC, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_EBONROC, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_EBONROC, ENCOUNTER_FAIL);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        wing_buffet_threat_drop(ctx, target, spell);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Shadow of Ebonroc on the tank (heals Ebonroc whenever the marked target is hit).
        if self.shadow_of_ebonroc_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SHADOW_OF_EBONROC)
            {
                self.shadow_of_ebonroc_ms = urand(25_000, 35_000);
            }
        } else {
            self.shadow_of_ebonroc_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: `boss_flamegorAI` — adds Frenzy.
const EMOTE_GENERIC_FRENZY: i32 = -1_000_002;
const SPELL_FRENZY: u32 = 23_342;

/// upstream: `boss_flamegorAI`.
pub struct FlamegorAi {
    common: DrakeCommon,
    frenzy_ms: u32,
}

impl Default for FlamegorAi {
    fn default() -> Self {
        FlamegorAi {
            common: DrakeCommon::new(),
            frenzy_ms: 10_000,
        }
    }
}

impl CreatureScript for FlamegorAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = FlamegorAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_FLAMEGOR, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_FLAMEGOR, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_FLAMEGOR, ENCOUNTER_FAIL);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        wing_buffet_threat_drop(ctx, target, spell);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Frenzy (a haste buff that also drives a periodic fire nova), announced with the emote.
        if self.frenzy_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_FRENZY) {
                ctx.script_text(EMOTE_GENERIC_FRENZY, None);
                self.frenzy_ms = urand(10_000, 15_000);
            }
        } else {
            self.frenzy_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: the `SAY_*` / `SPELL_*` of `boss_broodlord_lashlayer` + its `TYPE_LASHLAYER` slot.
const TYPE_LASHLAYER: u32 = 2;
const SAY_BROODLORD_AGGRO: i32 = -1_469_000;
const SPELL_CLEAVE: u32 = 15_284;
const SPELL_KNOCK_AWAY: u32 = 18_670;
const SPELL_BLAST_WAVE: u32 = 23_331;
const SPELL_MORTAL_STRIKE: u32 = 24_573;
/// The Suppression Devices lining the Broodlord corridor and the slow-aura trap they pulse while he
/// lives. upstream: `GO_SUPPRESSION_ENGINE` (179784) + `SPELL_SUPPRESSION_AURA` (22247), the
/// `go_ai_suppression` 5 s fume timer (vmangos — CMaNGOS classic leaves the cast unsupported).
const GO_SUPPRESSION_DEVICE: u32 = 179_784;
const SPELL_SUPPRESSION_AURA: u32 = 22_247;
/// How often each armed device pulses its trap aura (its fume clock is seeded anywhere inside
/// this window, so the corridor pulses staggered). upstream: the `go_ai_suppression`
/// constructor's `m_uiFumeTimer(urand(0, 5 * IN_MILLISECONDS))` + the 5 s reset.
const SUPPRESSION_PULSE_MS: u32 = 5_000;
/// A disarmed device rearms 30 s–2 min later while Broodlord lives. upstream:
/// `go_ai_suppression::OnLootStateChange` — `m_go->SetRespawnTime(urand(30, 2 * MINUTE))`.
const SUPPRESSION_REARM_MIN_MS: u32 = 30_000;
const SUPPRESSION_REARM_MAX_MS: u32 = 2 * 60_000;
/// …and never again once he is dead: upstream parks the GO for a flat week, beyond any instance
/// lifetime. upstream: `m_go->SetRespawnTime(7 * 24 * HOUR)`.
const SUPPRESSION_DEAD_REARM_MS: u32 = 7 * 24 * 3_600_000;

/// One tracked Suppression Device. Upstream hangs a `go_ai_suppression` AI on every device GO;
/// the instance carries the equivalent per-device state here.
struct SuppressionDevice {
    guid: ObjectGuid,
    /// Countdown to this device's next fume pulse. It keeps ticking while the device is disarmed
    /// — upstream's timer runs regardless, the pulse itself being gated on the loot state at fire
    /// time. upstream: `m_uiFumeTimer`.
    fume_ms: u32,
    /// `> 0` while disarmed: ms until the device rearms and its pulse resumes — the script-side
    /// stand-in for the GO's `GO_ACTIVATED` rearm clock (the engine's own rearm/visual rides the
    /// spawn's 7-day `spawntimesecs`). upstream: the `SetRespawnTime`-fed `m_rearmTimer`.
    rearm_ms: u32,
}

impl SuppressionDevice {
    /// A freshly created (armed) device, its fume clock seeded inside the pulse window.
    /// upstream: `go_ai_suppression(GameObject* go)`.
    fn armed(guid: ObjectGuid) -> Self {
        SuppressionDevice {
            guid,
            fume_ms: urand(0, SUPPRESSION_PULSE_MS),
            rearm_ms: 0,
        }
    }
}

/// upstream: `boss_broodlordAI` — a straightforward warrior gatekeeper. Deferred (no engine hook):
/// the `OnLeash` "I'll make you pay!" yell and the custom Z-leash that stops players kiting him up
/// the ramp out of the room.
#[expect(clippy::struct_field_names)]
pub struct BroodlordAi {
    cleave_ms: u32,
    knock_away_ms: u32,
    blast_wave_ms: u32,
    mortal_strike_ms: u32,
}

impl Default for BroodlordAi {
    fn default() -> Self {
        BroodlordAi {
            cleave_ms: 8_000,
            knock_away_ms: 12_000,
            blast_wave_ms: 20_000,
            mortal_strike_ms: 30_000,
        }
    }
}

impl CreatureScript for BroodlordAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = BroodlordAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_LASHLAYER, ENCOUNTER_IN_PROGRESS);
        ctx.script_text(SAY_BROODLORD_AGGRO, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_LASHLAYER, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_LASHLAYER, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Cleave on the tank.
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CLEAVE)
            {
                self.cleave_ms = 7_000;
            }
        } else {
            self.cleave_ms -= diff;
        }
        // Knock Away on the tank (a threat-shedding knockback).
        if self.knock_away_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KNOCK_AWAY)
            {
                self.knock_away_ms = urand(15_000, 30_000);
            }
        } else {
            self.knock_away_ms -= diff;
        }
        // Blast Wave (a fiery PBAoE).
        if self.blast_wave_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_BLAST_WAVE) {
                self.blast_wave_ms = urand(8_000, 16_000);
            }
        } else {
            self.blast_wave_ms -= diff;
        }
        // Mortal Strike on the tank.
        if self.mortal_strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MORTAL_STRIKE)
            {
                self.mortal_strike_ms = urand(25_000, 35_000);
            }
        } else {
            self.mortal_strike_ms -= diff;
        }
    }
}

// ── Chromaggus ──────────────────────────────────────────────────────────────────────────────────
// upstream: boss_chromaggus.cpp (`boss_chromaggus`).

/// Chromaggus's encounter slot. upstream: `blackwing_lair.h` `TYPE_CHROMAGGUS`.
const TYPE_CHROMAGGUS: u32 = 6;

// upstream: the `boss_chromaggus` `enum` (emote ids + spells).
const EMOTE_CHROMA_FRENZY_KILL: i32 = -1_000_001;
const EMOTE_CHROMA_FRENZY: i32 = -1_000_002;
const EMOTE_CHROMA_SHIMMER: i32 = -1_469_003;

/// His 5-school resistance shield (a dummy whose script is an upstream TODO). upstream: `SPELL_ELEMENTAL_SHIELD_BWL`.
const SPELL_ELEMENTAL_SHIELD_BWL: u32 = 22_276;
/// His haste frenzy. upstream: `SPELL_FRENZY`.
const SPELL_CHROMA_FRENZY: u32 = 23_128;
/// His sub-20% enrage. upstream: `SPELL_ENRAGE`.
const SPELL_CHROMA_ENRAGE: u32 = 23_537;
/// His random colour-affliction debuff (a dummy whose script is an upstream TODO). upstream: `SPELL_BROOD_AFFLICTION`.
const SPELL_BROOD_AFFLICTION: u32 = 23_173;

/// The five "left" breath weapons (one pinned per lockout). upstream: `InitiateBreath` left set
/// (Frost Burn / Incinerate / Time Lapse / Corrosive Acid / Ignite Flesh) — index `i` is event
/// `8446 + i`.
const LEFT_BREATHS: [u32; 5] = [23_187, 23_308, 23_310, 23_313, 23_315];
/// The five "right" breath weapons — index `i` is event `8451 + i`. upstream: `InitiateBreath` right
/// set.
const RIGHT_BREATHS: [u32; 5] = [23_189, 23_309, 23_312, 23_314, 23_316];
/// The selection spell Chromaggus casts on spawn: its dummy effect rolls two DIFFERENT breaths and
/// reports each to the instance through its own `SEND_EVENT` sub-spell.
/// upstream: `SPELL_BREATH_SELECTION` (23195).
const SPELL_BREATH_SELECTION: u32 = 23_195;
/// Its ten `SEND_EVENT` sub-spells (events 8446-8455). upstream: `SpellEffects.cpp` case 23195.
const BREATH_SELECTION_LEFT: [u32; 5] = [23_317, 23_318, 23_319, 23_320, 23_321];
const BREATH_SELECTION_RIGHT: [u32; 5] = [23_322, 23_323, 23_324, 23_325, 23_326];

/// His enrage threshold (20% health). upstream: `GetHealthPercent() < 20.0f`.
const CHROMA_ENRAGE_PCT: f32 = 0.20;

/// upstream: `boss_chromaggusAI`. His two breath weapons are rolled once (one left + one right) and
/// pinned on the instance for the lockout's lifetime; the rest is a straightforward timer kit.
pub struct ChromaggusAi {
    /// The lockout's left/right breath spells, read back from the instance after the selection cast.
    /// upstream: `m_breathLeftSpell` / `m_breathRightSpell`, both `GetData(TYPE_CHROMA_*BREATH)`.
    /// The `Default` roll is the fallback for a Chromaggus with no instance script answering (it is
    /// overwritten by the instance's pinned pair on `on_ai_init`).
    left_breath: u32,
    right_breath: u32,
    /// Whether the sub-20% enrage has fired (one-shot). upstream: the timerless `CHROMAGGUS_ENRAGE`.
    enraged: bool,
    elemental_shield_ms: u32,
    breath_left_ms: u32,
    breath_right_ms: u32,
    brood_ms: u32,
    frenzy_ms: u32,
}

impl Default for ChromaggusAi {
    fn default() -> Self {
        let mut rng = rand::rng();
        ChromaggusAi {
            left_breath: LEFT_BREATHS.choose(&mut rng).copied().unwrap_or(23_187),
            right_breath: RIGHT_BREATHS.choose(&mut rng).copied().unwrap_or(23_189),
            enraged: false,
            elemental_shield_ms: 0,
            breath_left_ms: 30_000,
            breath_right_ms: 60_000,
            brood_ms: 7_000,
            frenzy_ms: 15_000,
        }
    }
}

impl CreatureScript for ChromaggusAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Roll the lockout's breath pair and read it back. The roll is a no-op after the first
        // Chromaggus of the lockout — `WeeklyChromaticSelection` only writes a slot that is still
        // NOT_STARTED — so the pair is fixed for the instance's lifetime, and survives a restart with
        // the rest of the encounter state. upstream: the ctor's
        // `DoCastSpellIfCan(nullptr, SPELL_BREATH_SELECTION)` + the two `GetData` reads.
        ctx.cast_with_flags(None, SPELL_BREATH_SELECTION, 0);
        let (left, right) = (
            ctx.map_get_data(TYPE_CHROMA_LBREATH),
            ctx.map_get_data(TYPE_CHROMA_RBREATH),
        );
        if left != 0 {
            self.left_breath = left;
        }
        if right != 0 {
            self.right_breath = right;
        }
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Keep the pinned breaths (fixed for the lockout); reset the timer kit.
        self.enraged = false;
        self.elemental_shield_ms = 0;
        self.breath_left_ms = 30_000;
        self.breath_right_ms = 60_000;
        self.brood_ms = 7_000;
        self.frenzy_ms = 15_000;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_CHROMAGGUS, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_CHROMAGGUS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_CHROMAGGUS, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Enrage below 20% health (one-shot).
        if !self.enraged
            && ctx.health_pct() < CHROMA_ENRAGE_PCT
            && ctx.cast(me, SPELL_CHROMA_ENRAGE)
        {
            ctx.script_text(EMOTE_CHROMA_FRENZY, None);
            self.enraged = true;
        }
        // Elemental Shield (the Shimmer), every 45s.
        if self.elemental_shield_ms <= diff {
            if ctx.cast(me, SPELL_ELEMENTAL_SHIELD_BWL) {
                ctx.script_text(EMOTE_CHROMA_SHIMMER, None);
                self.elemental_shield_ms = 45_000;
            }
        } else {
            self.elemental_shield_ms -= diff;
        }
        // The two breaths, alternating on 60s cooldowns.
        if self.breath_left_ms <= diff {
            if ctx.cast(me, self.left_breath) {
                self.breath_left_ms = 60_000;
            }
        } else {
            self.breath_left_ms -= diff;
        }
        if self.breath_right_ms <= diff {
            if ctx.cast(me, self.right_breath) {
                self.breath_right_ms = 60_000;
            }
        } else {
            self.breath_right_ms -= diff;
        }
        // Brood Affliction (a random colour debuff), every 7s.
        if self.brood_ms <= diff {
            if ctx.cast(me, SPELL_BROOD_AFFLICTION) {
                self.brood_ms = 7_000;
            }
        } else {
            self.brood_ms -= diff;
        }
        // Frenzy, every 15s.
        if self.frenzy_ms <= diff {
            if ctx.cast(me, SPELL_CHROMA_FRENZY) {
                ctx.script_text(EMOTE_CHROMA_FRENZY_KILL, None);
                self.frenzy_ms = 15_000;
            }
        } else {
            self.frenzy_ms -= diff;
        }
    }
}

// ── Vaelastrasz the Corrupt ─────────────────────────────────────────────────────────────────────
// upstream: boss_vaelastrasz.cpp (`boss_vaelastrasz`).

/// His encounter slot. upstream: `blackwing_lair.h` `TYPE_VAELASTRASZ`.
const TYPE_VAELASTRASZ: u32 = 1;

// upstream: the `boss_vaelastrasz` `enum` (script_texts ids + spells + gossip).
const SAY_VAEL_LINE_1: i32 = -1_469_026;
const SAY_VAEL_LINE_2: i32 = -1_469_027;
const SAY_VAEL_LINE_3: i32 = -1_469_028;
const SAY_VAEL_HALFLIFE: i32 = -1_469_029;
const SAY_VAEL_KILLTARGET: i32 = -1_469_030;
/// Nefarius's two corruption lines over Vael, and the technician's cry as the crews scatter.
/// upstream: `SAY_NEFARIUS_CORRUPT_1`/`_2` / `SAY_TECHNICIAN_RUN`.
const SAY_NEFARIUS_CORRUPT_1: i32 = -1_469_006;
const SAY_NEFARIUS_CORRUPT_2: i32 = -1_469_032;
const SAY_TECHNICIAN_RUN: i32 = -1_469_034;
/// The Blackwing Technicians tormenting Vael, fleeing when the intro fires. upstream:
/// `NPC_BLACKWING_TECHNICIAN`.
const NPC_BLACKWING_TECHNICIAN: u32 = 13_996;
/// How far around Vael the fleeing technicians are looked for. upstream: the 40 yd grid scan.
const TECHNICIAN_SCAN_RANGE: f32 = 40.0;
/// The corruption beam Nefarius holds on Vael through the intro, and the red lightning that seals
/// it. upstream: `SPELL_NEFARIUS_CORRUPTION` / `SPELL_RED_LIGHTNING`.
const SPELL_NEFARIUS_CORRUPTION: u32 = 23_642;
const SPELL_RED_LIGHTNING: u32 = 19_484;
/// Where the intro summons Lord Victor Nefarius, before Vael's throne. upstream:
/// `aNefariusSpawnLoc`.
const NEFARIUS_INTRO_SPAWN: (f32, f32, f32, f32) = (-7466.16, -1040.80, 412.053, 2.146_75);
/// The intro Nefarius is a 25 s cinematic actor. upstream: `TEMPSPAWN_TIMED_DESPAWN, 25000`.
const NEFARIUS_INTRO_DESPAWN_MS: u32 = 25_000;
/// `UNIT_FLAG_UNINTERACTIBLE` — the intro Nefarius cannot be interacted with. upstream: Unit.h
/// 0x02000000.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_NPC_FLAG_GOSSIP` / `UNIT_NPC_FLAG_QUESTGIVER`, granted to Vael once the intro ends.
/// upstream: Unit.h.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x1;
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x2;
/// "Nefarius's Corruption" — accepting it starts the 5-hour Scepter clock. upstream:
/// `QUEST_NEFARIUS_CORRUPTION`.
const QUEST_NEFARIUS_CORRUPTION: u32 = 8_730;
/// Notify code: the instance starts Vael's corruption intro (areatrigger 3626). upstream:
/// `boss_vaelastraszAI::BeginIntro`.
const EVENT_VAEL_BEGIN_INTRO: u32 = 1;
/// The intro areatrigger in Vael's room. upstream: `AREATRIGGER_VAEL_INTRO`.
const AREATRIGGER_VAEL_INTRO: u32 = 3_626;

/// Buffs the raid with effectively infinite resources on aggro. upstream: `SPELL_ESSENCE_OF_THE_RED`.
const SPELL_ESSENCE_OF_THE_RED: u32 = 23_513;
const SPELL_VAEL_FLAME_BREATH: u32 = 23_461;
const SPELL_VAEL_FIRE_NOVA: u32 = 23_462;
const SPELL_VAEL_TAIL_SWEEP: u32 = 15_847;
const SPELL_BURNING_ADRENALINE_TANK: u32 = 18_173;
const SPELL_BURNING_ADRENALINE: u32 = 23_620;
const SPELL_VAEL_CLEAVE: u32 = 19_983;

/// The hostile faction he flips to once his speech ends. upstream: `FACTION_HOSTILE`.
const FACTION_HOSTILE: u32 = 14;
/// The two gossip pages of his pre-fight plea. upstream: `GOSSIP_TEXT_VAEL_1`/`_2`.
const GOSSIP_TEXT_VAEL_1: u32 = 7_156;
const GOSSIP_TEXT_VAEL_2: u32 = 7_256;
/// The option row on each page — `gossip_texts` ids, resolved per session locale.
/// upstream: `GOSSIP_ITEM_VAEL_1`/`_2` in `boss_vaelastrasz.cpp`.
const GOSSIP_ITEM_VAEL_1: i32 = -3_469_003;
const GOSSIP_ITEM_VAEL_2: i32 = -3_469_004;
/// `UNIT_STAND_STATE_DEAD` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;
/// He starts the encounter already wounded. upstream: `SetHealth(GetMaxHealth() * .3)`.
const VAEL_START_HEALTH_PCT: f32 = 0.30;
/// His low-health yell threshold. upstream: `GetHealthPercent() < 15.0f`.
const VAEL_HALFLIFE_PCT: f32 = 0.15;

/// upstream: `boss_vaelastraszAI`. The first player up the stairs plays the corruption intro
/// (the instance's areatrigger 3626 notifies this AI): Lord Victor Nefarius appears before the
/// throne, holds his corruption beam on Vael through two gloating lines, seals it with red
/// lightning, and Vael becomes speakable. He lies wounded at 30% health until a player speaks with
/// him; after his three-line plea he turns hostile and fights — Burning Adrenaline (tank + a mana
/// player), Flame Breath, Fire Nova, Cleave, Tail Sweep — having first gifted the raid Essence of
/// the Red. Accepting quest 8730 starts the instance's 5-hour Scepter clock.
pub struct VaelastraszAi {
    /// The corruption-intro beat timer + stage. upstream: `VAEL_INTRO` / `m_uiIntroPhase`.
    intro_ms: Option<u32>,
    intro_stage: u8,
    /// The intro-summoned Lord Victor Nefarius. upstream: `m_nefariusGuid`.
    nefarius: Option<ObjectGuid>,
    /// The pre-fight speech beat timer + stage. upstream: `VAEL_SPEECH` / `m_uiSpeechNum`.
    speech_ms: Option<u32>,
    speech_stage: u8,
    /// Whether his low-health line has fired (one-shot). upstream: the timerless `VAEL_LOW_HP_YELL`.
    halflife_yelled: bool,
    adrenaline_tank_ms: u32,
    adrenaline_target_ms: u32,
    flame_breath_ms: u32,
    fire_nova_ms: u32,
    cleave_ms: u32,
    tail_sweep_ms: u32,
}

impl Default for VaelastraszAi {
    fn default() -> Self {
        VaelastraszAi {
            intro_ms: None,
            intro_stage: 0,
            nefarius: None,
            speech_ms: None,
            speech_stage: 0,
            halflife_yelled: false,
            adrenaline_tank_ms: 45_000,
            adrenaline_target_ms: 15_000,
            flame_breath_ms: 11_000,
            fire_nova_ms: 5_000,
            cleave_ms: 8_000,
            tail_sweep_ms: 20_000,
        }
    }
}

impl VaelastraszAi {
    /// One beat of the Nefarius corruption cinematic; returns the delay to the next beat.
    /// upstream: `HandleIntro`.
    fn run_intro_stage(&mut self, ctx: &mut ScriptCtx<'_>) -> Option<u32> {
        let timer = match self.intro_stage {
            0 => {
                // Nefarius appears before the throne, untouchable for the scene. upstream: the
                // `SummonCreature` + `JustSummoned`'s `UNIT_FLAG_UNINTERACTIBLE`.
                let nefarius = ctx.summon_at(
                    NPC_LORD_VICTOR_NEFARIUS,
                    NEFARIUS_INTRO_SPAWN,
                    TempSpawn::timed_ooc_or_dead(NEFARIUS_INTRO_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.set_unit_flag_on(nefarius, UNIT_FLAG_UNINTERACTIBLE, true);
                self.nefarius = Some(nefarius);
                // The tormenting technicians on Vael's floor flee, running: the left-side crew
                // (east of him) on DB route 0, one of them crying out, the right-side crew on route 1.
                // Those on upper floors stay. upstream: the technician grid scan —
                // `GetPositionZ() > Vael + 1` skip, `SetWalk(false)`, `SAY_TECHNICIAN_RUN` once on the
                // left side, `MoveWaypoint(0)` left / `MoveWaypoint(1)` right.
                let (vael_x, _, vael_z, _) = ctx.position();
                let mut yelled = false;
                for technician in
                    ctx.creatures_near(NPC_BLACKWING_TECHNICIAN, TECHNICIAN_SCAN_RANGE)
                {
                    let Some((x, _, z, _)) = ctx.unit_position(technician) else {
                        continue;
                    };
                    if z > vael_z + 1.0 {
                        continue;
                    }
                    ctx.set_creature_walk(technician, false);
                    if x > vael_x {
                        if !yelled {
                            ctx.creature_text(technician, SAY_TECHNICIAN_RUN, None);
                            yelled = true;
                        }
                        ctx.creature_move_waypoint(technician, 0);
                    } else {
                        ctx.creature_move_waypoint(technician, 1);
                    }
                }
                Some(1_000)
            }
            1 => {
                // The corruption beam lands with the first gloat.
                if let Some(nefarius) = self.nefarius {
                    let me = ctx.me();
                    ctx.creature_cast_triggered(nefarius, me, SPELL_NEFARIUS_CORRUPTION);
                    ctx.creature_text(nefarius, SAY_NEFARIUS_CORRUPT_1, None);
                }
                Some(14_000)
            }
            2 => {
                if let Some(nefarius) = self.nefarius {
                    ctx.creature_text(nefarius, SAY_NEFARIUS_CORRUPT_2, None);
                }
                Some(2_000)
            }
            _ => {
                // Red lightning seals the corruption; Vael may now be spoken to.
                if let Some(nefarius) = self.nefarius {
                    let me = ctx.me();
                    ctx.creature_cast(nefarius, me, SPELL_RED_LIGHTNING);
                }
                ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
                ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                ctx.remove_aura(SPELL_NEFARIUS_CORRUPTION);
                None
            }
        };
        self.intro_stage += 1;
        timer
    }
}

impl CreatureScript for VaelastraszAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VaelastraszAi::default();
        // He lies wounded at 30% health until spoken to. upstream: Reset + the ctor stand state.
        ctx.set_stand_state(STAND_STATE_DEAD);
        ctx.set_health_pct(VAEL_START_HEALTH_PCT);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The instance saw a player cross areatrigger 3626 — start the corruption intro (once).
        // upstream: `AreaTrigger_at_vaelastrasz` → `BeginIntro` (a 1 s lead-in + `SetData` SPECIAL).
        if event == EVENT_VAEL_BEGIN_INTRO && self.intro_ms.is_none() && self.intro_stage == 0 {
            ctx.map_set_data(TYPE_VAELASTRASZ, ENCOUNTER_SPECIAL);
            self.intro_ms = Some(1_000);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // Accepting "Nefarius's Corruption" starts the instance's 5-hour Scepter of the Shifting
        // Sands clock. upstream: `QuestAccept_boss_vaelastrasz`.
        if quest == QUEST_NEFARIUS_CORRUPTION {
            ctx.map_set_data(TYPE_QUEST_SCEPTER, ENCOUNTER_IN_PROGRESS);
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: `GossipHello_boss_vaelastrasz`.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        ctx.send_gossip_menu_ids(
            player,
            GOSSIP_TEXT_VAEL_1,
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_ITEM_VAEL_1,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )],
        );
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // The page each row opens is chosen by the row's own action, not by how many pages the
        // player has clicked through. upstream: `GossipSelect_boss_vaelastrasz`.
        if action == gossip_action::INFO_DEF + 1 {
            ctx.send_gossip_menu_ids(
                player,
                GOSSIP_TEXT_VAEL_2,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_VAEL_2,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 2,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 2 {
            ctx.close_gossip(player);
            // Begin his plea: stand up and start the speech beats. upstream: `BeginSpeech`.
            if self.speech_ms.is_none() && self.speech_stage == 0 {
                ctx.script_text(SAY_VAEL_LINE_1, None);
                ctx.set_stand_state(STAND_STATE_STAND);
                self.speech_ms = Some(10_000);
            }
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_VAELASTRASZ, ENCOUNTER_IN_PROGRESS);
        let me = ctx.me();
        ctx.cast(me, SPELL_ESSENCE_OF_THE_RED);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_VAELASTRASZ, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_VAELASTRASZ, ENCOUNTER_FAIL);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // upstream: a 1-in-5 chance to taunt the slain player.
        if urand(0, 4) == 0 {
            ctx.script_text(SAY_VAEL_KILLTARGET, Some(victim));
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The corruption intro plays out before anything else. upstream: `HandleIntro`.
        if let Some(remaining) = self.intro_ms {
            if remaining <= diff {
                self.intro_ms = self.run_intro_stage(ctx);
            } else {
                self.intro_ms = Some(remaining - diff);
            }
        }
        // The pre-fight speech runs before combat. upstream: `HandleSpeech`.
        if let Some(remaining) = self.speech_ms {
            if remaining <= diff {
                self.speech_ms = match self.speech_stage {
                    0 => {
                        ctx.script_text(SAY_VAEL_LINE_2, None);
                        self.speech_stage = 1;
                        Some(16_000)
                    }
                    1 => {
                        ctx.script_text(SAY_VAEL_LINE_3, None);
                        self.speech_stage = 2;
                        Some(10_000)
                    }
                    _ => {
                        // "I must fight this!" — he turns hostile and engages.
                        let me = ctx.me();
                        ctx.set_creature_faction_temporary(
                            me,
                            FACTION_HOSTILE,
                            TEMPFACTION_RESTORE_RESPAWN,
                        );
                        ctx.set_in_combat_with_zone();
                        None
                    }
                };
            } else {
                self.speech_ms = Some(remaining - diff);
            }
        }

        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Low-health yell (one-shot).
        if !self.halflife_yelled && ctx.health_pct() < VAEL_HALFLIFE_PCT {
            ctx.script_text(SAY_VAEL_HALFLIFE, None);
            self.halflife_yelled = true;
        }
        // Burning Adrenaline on the tank.
        if self.adrenaline_tank_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_BURNING_ADRENALINE_TANK)
            {
                self.adrenaline_tank_ms = 45_000;
            }
        } else {
            self.adrenaline_tank_ms -= diff;
        }
        // Burning Adrenaline on a random mana-user.
        if self.adrenaline_target_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_BURNING_ADRENALINE)
            {
                self.adrenaline_target_ms = 15_000;
            }
        } else {
            self.adrenaline_target_ms -= diff;
        }
        // Flame Breath on the tank.
        if self.flame_breath_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VAEL_FLAME_BREATH)
            {
                self.flame_breath_ms = urand(4_000, 8_000);
            }
        } else {
            self.flame_breath_ms -= diff;
        }
        // Fire Nova (an area burst).
        if self.fire_nova_ms <= diff {
            if ctx.cast(me, SPELL_VAEL_FIRE_NOVA) {
                self.fire_nova_ms = 5_000;
            }
        } else {
            self.fire_nova_ms -= diff;
        }
        // Cleave on the tank.
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VAEL_CLEAVE)
            {
                self.cleave_ms = 15_000;
            }
        } else {
            self.cleave_ms -= diff;
        }
        // Tail Sweep (rear-arc knock).
        if self.tail_sweep_ms <= diff {
            if ctx.cast(me, SPELL_VAEL_TAIL_SWEEP) {
                self.tail_sweep_ms = 20_000;
            }
        } else {
            self.tail_sweep_ms -= diff;
        }
    }
}

// ── Razorgore the Untamed (boss_razorgore) ──────────────────────────────────────────────────────
// upstream: boss_razorgore.cpp (the combat half — phase 2). The orb-control / egg-destruction intro
// event lives in `instance_blackwing_lair`, which releases him via `on_notify` once the eggs fall.

/// Razorgore's encounter slot. upstream: `blackwing_lair.h` `TYPE_RAZORGORE`.
const TYPE_RAZORGORE: u32 = 0;

const SPELL_CONFLAGRATION: u32 = 23_023;
const SPELL_FIREBALL_VOLLEY: u32 = 22_425;
const SPELL_WARSTOMP: u32 = 24_375;
const SPELL_RAZ_CLEAVE: u32 = 19_632;
const SPELL_RAZ_DOUBLE_ATTACK: u32 = 18_943;
/// The full heal Razorgore gets when the egg event ends and he turns on the raid. upstream:
/// `SPELL_WARMING_FLAMES`.
const SPELL_WARMING_FLAMES: u32 = 23_040;

/// The instance signals the egg event is over — drop death prevention and fight. upstream:
/// `AI_EVENT_CUSTOM_A`.
const EVENT_RAZORGORE_RELEASE: u32 = 1;
const SPELL_RAZORGORE_ROOM_EXPLOSION: u32 = 23_024;
const SAY_RAZORGORE_DEATH: i32 = -1_469_025;

/// upstream: `boss_razorgoreAI`. Phase 1 he is mind-controlled by a raider driving the orb against
/// the dragonkin waves (his AI is suspended while charmed); death prevention keeps a botched event
/// from killing him outright. When the eggs are destroyed the instance releases him: he heals to full
/// (Warming Flames) and turns on the raid with Conflagration, Fireball Volley, War Stomp, and Cleave.
#[expect(
    clippy::struct_field_names,
    reason = "every field is a timer; the `_ms` suffix is its unit"
)]
pub struct RazorgoreAi {
    conflagration_ms: u32,
    fireball_volley_ms: u32,
    warstomp_ms: u32,
    cleave_ms: u32,
}

impl Default for RazorgoreAi {
    fn default() -> Self {
        RazorgoreAi {
            conflagration_ms: urand(10_000, 15_000),
            fireball_volley_ms: urand(15_000, 20_000),
            warstomp_ms: 30_000,
            cleave_ms: urand(4_000, 8_000),
        }
    }
}

impl RazorgoreAi {
    /// Fails the egg event, detonates the room, and leaves the reset spawn absent for five seconds.
    /// upstream: `instance_blackwing_lair::SetData(TYPE_RAZORGORE, FAIL)`.
    fn fail_encounter(ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_RAZORGORE, ENCOUNTER_FAIL);
        ctx.script_text(SAY_RAZORGORE_DEATH, None);
        let me = ctx.me();
        ctx.cast_triggered_untargeted(SPELL_RAZORGORE_ROOM_EXPLOSION);
        ctx.despawn_creature_after(me, 5_000);
    }
}

impl CreatureScript for RazorgoreAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the `boss_razorgoreAI` constructor — `m_creature->SetWalk(false)`.
        ctx.set_walk(false);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = RazorgoreAi::default();
        // Death prevention holds through the egg event. upstream: `SetDeathPrevention(true)`.
        ctx.set_death_prevention(true);
        // What his possessor's bar offers. upstream: his `CharmedSpellList` (absent from this DB).
        ctx.set_charmed_spells(&RAZORGORE_POSSESS_BAR);
        ctx.cast_with_flags(
            None,
            SPELL_RAZ_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_RAZORGORE_RELEASE {
            // Eggs destroyed — he is freed, heals to full, and fights for real. upstream: the
            // `AI_EVENT_CUSTOM_A` release.
            ctx.set_death_prevention(false);
            ctx.set_melee_enabled(true);
            ctx.remove_aura(SPELL_POSSESS_VISUAL);
            ctx.cast_triggered_untargeted(SPELL_WARMING_FLAMES);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // The possess visual comes off as he enters combat. upstream: `boss_razorgoreAI::Aggro`.
        ctx.remove_aura(SPELL_POSSESS_VISUAL);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        // He nearly died while still controlled — the event has failed. upstream: `JustPreventedDeath`.
        Self::fail_encounter(ctx);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        Self::fail_encounter(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.conflagration_ms <= diff {
            if ctx.cast(me, SPELL_CONFLAGRATION) {
                self.conflagration_ms = urand(15_000, 25_000);
            }
        } else {
            self.conflagration_ms -= diff;
        }
        if self.fireball_volley_ms <= diff {
            if ctx.cast(me, SPELL_FIREBALL_VOLLEY) {
                self.fireball_volley_ms = urand(15_000, 20_000);
            }
        } else {
            self.fireball_volley_ms -= diff;
        }
        if self.warstomp_ms <= diff {
            if ctx.cast(me, SPELL_WARSTOMP) {
                self.warstomp_ms = 30_000;
            }
        } else {
            self.warstomp_ms -= diff;
        }
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_RAZ_CLEAVE)
            {
                self.cleave_ms = urand(4_000, 8_000);
            }
        } else {
            self.cleave_ms -= diff;
        }
    }
}

// ── Nefarian (boss_nefarian) ────────────────────────────────────────────────────────────────────
// upstream: boss_nefarian.cpp. He spawns in the sky (summoned by the instance as Victor Nefarius
// vanishes), flies his `creature_movement_template` path 0 down to the throne-room floor, and joins
// the fight 4 s after touching down.

/// Nefarian's encounter slot. upstream: `blackwing_lair.h` `TYPE_NEFARIAN`.
const TYPE_NEFARIAN: u32 = 7;

const SAY_NEF_AGGRO: i32 = -1_469_007;
const SAY_NEF_XHEALTH: i32 = -1_469_008;
const SAY_NEF_SHADOW_FLAME: i32 = -1_469_009;
const SAY_NEF_RAISE_SKELETONS: i32 = -1_469_010;
const SAY_NEF_SLAY: i32 = -1_469_011;
const SAY_NEF_DEATH: i32 = -1_469_012;

const SPELL_SHADOW_FLAME_PASSIVE: u32 = 22_992;
const SPELL_SHADOWFLAME: u32 = 22_539;
const SPELL_BELLOWING_ROAR: u32 = 22_686;
const SPELL_VEIL_OF_SHADOW: u32 = 22_687;
const SPELL_NEF_CLEAVE: u32 = 19_983;
const SPELL_TAIL_LASH: u32 = 23_364;
const SPELL_RAISE_DRAKONID: u32 = 23_362;
const SPELL_NEF_DOUBLE_ATTACK: u32 = 19_818;
const SPELL_SPEED_BURST: u32 = 25_184;

/// Phase 3 (Raise Drakonid) opens below this health; the low-health yell at 5%. upstream: the
/// `GetHealthPercent()` gates.
const NEF_PHASE3_PCT: f32 = 0.20;
const NEF_LOW_HP_PCT: f32 = 0.05;

/// The class-call table: each `(class id, spell, yell)`. upstream: the `getClass()` switch.
/// Class ids are the vanilla `Classes` enum. upstream: SharedDefines.h.
const NEF_CLASS_CALLS: [(u8, u32, i32); 9] = [
    (1, 23_397, -1_469_014),  // Warrior — Berserk
    (2, 23_418, -1_469_017),  // Paladin — Siphon Blessing
    (3, 23_436, -1_469_020),  // Hunter — bow break
    (4, 23_414, -1_469_021),  // Rogue — Paralyze
    (5, 23_401, -1_469_016),  // Priest — Corrupted Healing
    (7, 23_425, -1_469_018),  // Shaman — totems
    (8, 23_410, -1_469_013),  // Mage — Wild Magic
    (9, 23_427, -1_469_019),  // Warlock — Infernals
    (11, 23_398, -1_469_015), // Druid — Cat Form
];

/// Per-spell class filter for Nefarian's nine class calls. The cast gathers the raid normally, then
/// keeps only players of the selected class. upstream: classic/src/game/Spells/Spell.cpp
/// [`Spell::OnCheckTarget`] cases 23397-23436.
pub struct NefarianClassCall {
    class: u8,
}

impl NefarianClassCall {
    /// Builds the filter for one vanilla `CLASS_*` id.
    pub const fn new(class: u8) -> Self {
        Self { class }
    }
}

impl SpellScript for NefarianClassCall {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        class_call_matches(self.class, ctx.unit_class(ctx.me()))
    }
}

const fn class_call_matches(required: u8, target: u8) -> bool {
    required == target
}

const CORRUPTED_TOTEM_SPELLS: [u32; 4] = [23_419, 23_420, 23_422, 23_423];

/// Shaman class-call periodic dummy (23424): each tick summons one random corrupted totem.
/// upstream: classic/src/game/Spells/SpellEffects.cpp [`Spell::EffectDummy`] case 23424.
pub struct CorruptedTotems;

impl SpellScript for CorruptedTotems {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let index = rand::rng().random_range(0..CORRUPTED_TOTEM_SPELLS.len());
        let spell = CORRUPTED_TOTEM_SPELLS
            .get(index)
            .copied()
            .expect("random index is within the non-empty corrupted totem table");
        ctx.creature_cast_triggered_at_self(caster, spell);
    }
}

/// Warlock class-call aura (23427): its holder periodically summons the Infernal child spell 23426.
/// upstream: classic/src/game/Spells/SpellAuras.cpp [`Aura::TriggerSpell`] case 23427.
pub struct SummonInfernals;

impl AuraScript for SummonInfernals {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let holder = ctx.me();
        ctx.creature_cast_triggered_at_self(holder, 23_426);
    }
}

/// The skeletal drakonid his 20% Raise Undead Drakonid call brings up. upstream:
/// `NPC_BONE_CONSTRUCT`.
const NPC_BONE_CONSTRUCT: u32 = 14_605;
/// How long a Bone Construct's body lies. upstream: `SetCorpseDelay(5)`.
const BONE_CONSTRUCT_CORPSE_DELAY_SECS: u32 = 5;

/// upstream: `boss_nefarianAI`. The black dragon end-boss: Shadow Flame, Bellowing Roar (a raid
/// fear), Veil of Shadow (a heal debuff on the tank), Cleave, Tail Lash, and the signature Class Call
/// — a class-specific curse on a random raider with a matching taunt. At 20% he Raises Drakonid (the
/// bone constructs from the fallen drakonid), and yells at 5%.
pub struct NefarianAi {
    shadow_flame_yell_ms: Option<u32>,
    /// Countdown from touching down to joining the fight. upstream: the `NEFARIAN_ATTACK_START`
    /// custom action (4 s after the landing node).
    attack_start_ms: Option<u32>,
    /// Whether he has landed and joined the fight — his combat actions are added disabled and only
    /// `HandleAttackStart` arms them. upstream: `AddCombatAction(..., true)` + `ResetCombatAction`.
    engaged: bool,
    shadow_flame_ms: u32,
    bellowing_roar_ms: u32,
    veil_ms: u32,
    cleave_ms: u32,
    tail_lash_ms: u32,
    class_call_ms: u32,
    raised_drakonid: bool,
    low_hp_yelled: bool,
}

impl Default for NefarianAi {
    fn default() -> Self {
        NefarianAi {
            shadow_flame_yell_ms: None,
            attack_start_ms: None,
            engaged: false,
            shadow_flame_ms: 12_000,
            bellowing_roar_ms: 30_000,
            veil_ms: 15_000,
            cleave_ms: 7_000,
            tail_lash_ms: 10_000,
            class_call_ms: 35_000,
            raised_drakonid: false,
            low_hp_yelled: false,
        }
    }
}

impl NefarianAi {
    /// Landed: he becomes a fighter. Melee and chasing on, Speed Burst off (he fights at his own run
    /// speed), the zone pulled into combat, attackable at last (the template's UNINTERACTIBLE only
    /// covers the fly-in), a random attacker engaged, and his combat actions armed.
    /// upstream: `boss_nefarianAI::HandleAttackStart`.
    fn handle_attack_start(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_melee_enabled(true);
        ctx.set_react_state(REACT_AGGRESSIVE);
        ctx.remove_aura(SPELL_SPEED_BURST);
        ctx.set_combat_movement(true);
        ctx.set_in_combat_with_zone();
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        if let Some(target) = ctx.random_attacker() {
            ctx.attack(target);
        }
        let fresh = NefarianAi::default();
        self.shadow_flame_ms = fresh.shadow_flame_ms;
        self.bellowing_roar_ms = fresh.bellowing_roar_ms;
        self.veil_ms = fresh.veil_ms;
        self.cleave_ms = fresh.cleave_ms;
        self.tail_lash_ms = fresh.tail_lash_ms;
        self.class_call_ms = fresh.class_call_ms;
        self.engaged = true;
    }
}

/// The landing node of his fly-in path (0): he touches down here. upstream: `MovementInform` case 9.
const NEF_LANDING_POINT: u32 = 9;
/// The fly-in node he gives his aggro yell at. upstream: `MovementInform` case 1.
const NEF_AGGRO_YELL_POINT: u32 = 1;
/// From touching down to the fight. upstream: `ResetTimer(NEFARIAN_ATTACK_START, 4000)`.
const NEF_ATTACK_START_MS: u32 = 4_000;
/// From his spawn to "Let the games begin!". upstream: `ResetTimer(NEFARIAN_INITIAL_YELL, 10s)`.
const NEF_INITIAL_YELL_MS: u32 = 10_000;
/// upstream: `EMOTE_ONESHOT_LAND`.
const EMOTE_ONESHOT_LAND: u32 = 293;
/// upstream: `ReactStates` `REACT_PASSIVE` / `REACT_AGGRESSIVE`.
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;

impl CreatureScript for NefarianAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // He arrives in flight, passive, neither swinging nor chasing until he lands.
        // upstream: the `boss_nefarianAI` constructor (`SetReactState(REACT_PASSIVE)`,
        // `SetHover(true)`, `SetMeleeEnabled(false)`, `SetCombatMovement(false)`).
        let me = ctx.me();
        ctx.set_react_state(REACT_PASSIVE);
        ctx.set_summon_hover(me, true);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = NefarianAi::default();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // The Bone Constructs' bodies lie only five seconds. upstream: `JustSummoned`.
        if entry == NPC_BONE_CONSTRUCT {
            ctx.set_creature_corpse_delay(summon, BONE_CONSTRUCT_CORPSE_DELAY_SECS);
        }
    }

    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Self-buffs, the delayed opening yell, and the fly-in: running along his
        // `creature_movement_template` path 0 down from the sky to the throne-room floor.
        // upstream: `JustRespawned` + `StartLanding` (`SetWalk(false)` + `MoveWaypoint(0)`).
        let me = ctx.me();
        ctx.cast_with_flags(
            None,
            SPELL_SPEED_BURST,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_NEF_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_SHADOW_FLAME_PASSIVE,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        self.shadow_flame_yell_ms = Some(NEF_INITIAL_YELL_MS);
        ctx.set_escort_run(true);
        ctx.creature_move_path(me, 0);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type != world_core::scripts::WAYPOINT_MOTION_TYPE {
            return;
        }
        match point_id {
            NEF_AGGRO_YELL_POINT => ctx.script_text(SAY_NEF_AGGRO, None),
            NEF_LANDING_POINT => {
                // Stop flying and land, then join the fight 4 s later. upstream: `MovementInform`
                // case 9 (`HandleEmote(EMOTE_ONESHOT_LAND)`, `SetLevitate(false)`,
                // `SetHover(false)`, `ResetTimer(NEFARIAN_ATTACK_START, 4000)`, `MoveIdle()`).
                let me = ctx.me();
                ctx.emote(EMOTE_ONESHOT_LAND);
                ctx.set_levitate(false);
                ctx.set_summon_hover(me, false);
                self.attack_start_ms = Some(NEF_ATTACK_START_MS);
                ctx.park();
            }
            _ => {}
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // A one-in-five slay taunt. upstream: `KilledUnit` (`urand(0, 4)`).
        if urand(0, 4) == 0 {
            ctx.script_text(SAY_NEF_SLAY, Some(victim));
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_NEF_DEATH, None);
        ctx.map_set_data(TYPE_NEFARIAN, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_NEFARIAN, ENCOUNTER_FAIL);
        let me = ctx.me();
        ctx.despawn_creature_after(me, 1);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The "Let the games begin!" shout lands a few seconds in. upstream: `HandleInitialYell`.
        if let Some(remaining) = self.shadow_flame_yell_ms {
            if remaining <= diff {
                self.shadow_flame_yell_ms = None;
                ctx.script_text(SAY_NEF_SHADOW_FLAME, None);
            } else {
                self.shadow_flame_yell_ms = Some(remaining - diff);
            }
        }
        // Touched down: the fight starts 4 s later. upstream: the `NEFARIAN_ATTACK_START` action.
        if let Some(remaining) = self.attack_start_ms {
            if remaining <= diff {
                self.attack_start_ms = None;
                self.handle_attack_start(ctx);
            } else {
                self.attack_start_ms = Some(remaining - diff);
            }
        }
        if !self.engaged || ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Phase 3 at 20%: raise the fallen drakonid as bone constructs (once).
        if !self.raised_drakonid
            && ctx.health_pct() < NEF_PHASE3_PCT
            && ctx.cast(me, SPELL_RAISE_DRAKONID)
        {
            self.raised_drakonid = true;
            ctx.script_text(SAY_NEF_RAISE_SKELETONS, None);
        }
        // Low-health yell at 5% (once).
        if !self.low_hp_yelled && ctx.health_pct() < NEF_LOW_HP_PCT {
            self.low_hp_yelled = true;
            ctx.script_text(SAY_NEF_XHEALTH, None);
        }
        if self.shadow_flame_ms <= diff {
            if ctx.cast(me, SPELL_SHADOWFLAME) {
                self.shadow_flame_ms = 12_000;
            }
        } else {
            self.shadow_flame_ms -= diff;
        }
        if self.bellowing_roar_ms <= diff {
            if ctx.cast(me, SPELL_BELLOWING_ROAR) {
                self.bellowing_roar_ms = 30_000;
            }
        } else {
            self.bellowing_roar_ms -= diff;
        }
        if self.veil_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VEIL_OF_SHADOW)
            {
                self.veil_ms = 15_000;
            }
        } else {
            self.veil_ms -= diff;
        }
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_NEF_CLEAVE)
            {
                self.cleave_ms = 7_000;
            }
        } else {
            self.cleave_ms -= diff;
        }
        if self.tail_lash_ms <= diff {
            if ctx.cast(me, SPELL_TAIL_LASH) {
                self.tail_lash_ms = 10_000;
            }
        } else {
            self.tail_lash_ms -= diff;
        }
        // Class Call: a class-specific curse on a random raider, with the matching taunt.
        if self.class_call_ms <= diff {
            if let Some(target) = ctx.random_player_attacker() {
                let class = ctx.unit_class(target);
                if let Some(&(_, spell, yell)) =
                    NEF_CLASS_CALLS.iter().find(|&&(c, _, _)| c == class)
                    && ctx.cast(me, spell)
                {
                    ctx.script_text(yell, None);
                    self.class_call_ms = urand(35_000, 40_000);
                }
            }
        } else {
            self.class_call_ms -= diff;
        }
    }
}

// ── Lord Victor Nefarius (boss_victor_nefarius) — the Nefarian intro event ──────────────────────
// upstream: boss_victor_nefarius.cpp.

const SAY_GAMESBEGIN_1: i32 = -1_469_004;
const SAY_GAMESBEGIN_2: i32 = -1_469_005;
/// The three gossip menu bodies of his taunt. upstream: `GOSSIP_TEXT_NEFARIUS_1/2/3`.
const GOSSIP_TEXT_NEFARIUS_1: u32 = 7_134;
const GOSSIP_TEXT_NEFARIUS_2: u32 = 7_198;
const GOSSIP_TEXT_NEFARIUS_3: u32 = 7_199;
/// The option row on each page — `gossip_texts` ids, resolved per session locale.
/// upstream: `GOSSIP_ITEM_NEFARIUS_1`..`_3` in `boss_victor_nefarius.cpp`.
const GOSSIP_ITEM_NEFARIUS_1: i32 = -3_469_000;
const GOSSIP_ITEM_NEFARIUS_2: i32 = -3_469_001;
const GOSSIP_ITEM_NEFARIUS_3: i32 = -3_469_002;

const SPELL_SHADOWBOLT_VOLLEY: u32 = 22_665;
const SPELL_NEF_SILENCE: u32 = 22_666;
const SPELL_SHADOW_COMMAND: u32 = 22_667;
const SPELL_NEFARIUS_SHADOWBOLT: u32 = 22_677;
const SPELL_NEF_FEAR: u32 = 22_678;
/// Phase-1 immunity barrier (all-school immunity) — Nefarius cannot be touched until he becomes
/// Nefarian. upstream: `SPELL_NEFARIUS_BARRIER`.
const SPELL_NEFARIUS_BARRIER: u32 = 22_663;
/// His phase-1 teleport: its second dummy effect blinks him to one of nine spots around the room
/// (22668-22676, the core's `case 22664`). upstream: `SPELL_SHADOWBLINK`.
const SPELL_SHADOWBLINK: u32 = 22_664;
/// The first blink after the opening one, then the repeat window. upstream: `AddCombatAction(
/// NEFARIUS_SHADOW_BLINK, 40s)` and `ResetCombatAction(action, urand(30s, 40s))`.
const NEFARIUS_FIRST_BLINK_MS: u32 = 40_000;
/// The black dragonflight faction he turns to for phase 1. upstream: `FACTION_BLACK_DRAGON`.
const FACTION_BLACK_DRAGON: u32 = 103;
/// Blackwing Lair — Lord Victor Nefarius' script acts only here. upstream: `MAP_ID_BWL`.
const MAP_ID_BWL: u32 = 469;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`, dropped when phase 1 opens. upstream: Unit.h 0x00000100.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

/// The five drakonid tunnel spawners (black / red / green / bronze / blue) — index `i` is event
/// `8520 + i` for the left tunnel and `8525 + i` for the right. upstream: `NPC_*_SPAWNER`.
const DRAKONID_SPAWNERS: [u32; 5] = [14_307, 14_309, 14_310, 14_311, 14_312];
/// The selection spell Nefarius casts before opening the tunnels: its dummy effect rolls two
/// DIFFERENT drakonid flights and reports each to the instance through its own `SEND_EVENT`
/// sub-spell. upstream: `SPELL_TUNNEL_SELECTION` (23343).
const SPELL_TUNNEL_SELECTION: u32 = 23_343;
/// Its ten `SEND_EVENT` sub-spells (events 8520-8529). upstream: `SpellEffects.cpp` case 23343.
const TUNNEL_SELECTION_LEFT: [u32; 5] = [23_344, 23_345, 23_346, 23_347, 23_348];
const TUNNEL_SELECTION_RIGHT: [u32; 5] = [23_349, 23_350, 23_351, 23_352, 23_353];
/// The two tunnel openings the spawners appear at. upstream: `aNefarianLocs[0]`/`[1]`.
const NEFA_SPAWNER_LEFT: (f32, f32, f32, f32) = (-7599.32, -1191.72, 475.545, 5.0);
const NEFA_SPAWNER_RIGHT: (f32, f32, f32, f32) = (-7526.27, -1135.04, 473.445, 5.0);
/// The spawners live for an hour (the event's lifetime). upstream: `HOUR * IN_MILLISECONDS`.
const NEFA_SPAWNER_DESPAWN_MS: u32 = 3_600_000;

/// upstream: `boss_victor_nefariusAI`. He sits behind a gossip; the three taunting replies trigger
/// his "Let the games begin!" intro, after which he barriers himself (wholly immune), shadow-blinks
/// to rain Shadow Bolt / Fear / Shadowbolt Volley / Silence / Shadow Command on the raid while two
/// drakonid spawners flood the room. Once enough drakonid fall, the instance descends Nefarian and
/// notifies Nefarius to vanish.
pub struct VictorNefariusAi {
    /// Intro dialogue beat (`Some` while the "games begin" speech plays). upstream: the `DialogueHelper`.
    intro_ms: Option<u32>,
    intro_stage: u8,
    fighting: bool,
    shadow_bolt_ms: u32,
    fear_ms: u32,
    volley_ms: u32,
    silence_ms: u32,
    shadow_command_ms: u32,
    shadow_blink_ms: u32,
}

impl Default for VictorNefariusAi {
    fn default() -> Self {
        VictorNefariusAi {
            intro_ms: None,
            intro_stage: 0,
            fighting: false,
            shadow_bolt_ms: 3_000,
            fear_ms: 8_000,
            volley_ms: 13_000,
            silence_ms: 23_000,
            shadow_command_ms: 30_000,
            shadow_blink_ms: NEFARIUS_FIRST_BLINK_MS,
        }
    }
}

impl VictorNefariusAi {
    /// Begins phase 1: turns hostile and immune, pulls the raid, and opens the two drakonid tunnels
    /// with a random spawner each. upstream: the `SPELL_SHADOWBLINK` dialogue step.
    fn begin_combat(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.fighting = true;
        // Hostile for the fight only: a wipe's run home (or a respawn) gives the original faction
        // back, so the raid can talk to him again. upstream: `SetFactionTemporary(
        // FACTION_BLACK_DRAGON, TEMPFACTION_RESTORE_REACH_HOME | TEMPFACTION_RESTORE_RESPAWN)`.
        ctx.set_faction_temporary(
            FACTION_BLACK_DRAGON,
            TEMPFACTION_RESTORE_REACH_HOME | TEMPFACTION_RESTORE_RESPAWN,
        );
        // The Nefarius Barrier (untouchable in phase 1), then the opening Shadowblink away from his
        // throne. upstream: `DoCastSpellIfCan(nullptr, SPELL_NEFARIUS_BARRIER, CAST_TRIGGERED)` +
        // `DoCastSpellIfCan(nullptr, SPELL_SHADOWBLINK)`.
        let me = ctx.me();
        // The lockout's drakonid pair is rolled first, as upstream's ctor does long before the
        // Shadowblink — an untriggered cast, so the Shadowblink's cast bar would refuse it.
        // upstream: `m_creature->CastSpell(nullptr, SPELL_TUNNEL_SELECTION, TRIGGERED_NONE)`.
        ctx.creature_cast_untargeted(me, SPELL_TUNNEL_SELECTION);
        ctx.cast_triggered_untargeted(SPELL_NEFARIUS_BARRIER);
        ctx.cast(me, SPELL_SHADOWBLINK);
        // upstream: `RemoveFlag(UNIT_FLAG_IMMUNE_TO_PLAYER)` + `SetFlag(UNIT_FLAG_UNINTERACTIBLE)`.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_combat_movement(false); // he shadow-blinks, never walks.
        ctx.map_set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        ctx.set_in_combat_with_zone();
        // The lockout's two drakonid flights flood the room. The selection is cast here rather than
        // in `on_ai_init` because that is the one place it is consumed and the only path that is
        // BWL-only (upstream's ctor cast carries an explicit `GetMapId() != MAP_ID_BWL` bail — the
        // same entry stands in the UBRS stadium). It is still once-per-lockout: the event handler
        // only writes a slot that is still NOT_STARTED, so a re-pull re-rolls nothing. upstream: the
        // ctor's `DoCastSpellIfCan(nullptr, SPELL_TUNNEL_SELECTION)` + the two `GetData` summons in
        // the `SPELL_SHADOWBLINK` dialogue step. (The untriggered selection cast went out above,
        // ahead of the Shadowblink cast bar that would have refused it.)
        let mut fallback = DRAKONID_SPAWNERS;
        fallback.shuffle(&mut rand::rng());
        let left = match ctx.map_get_data(TYPE_NEFA_LTUNNEL) {
            0 => fallback[0],
            pinned => pinned,
        };
        let right = match ctx.map_get_data(TYPE_NEFA_RTUNNEL) {
            0 => fallback[1],
            pinned => pinned,
        };
        ctx.summon_at(
            left,
            NEFA_SPAWNER_LEFT,
            TempSpawn::timed_ooc_or_dead(NEFA_SPAWNER_DESPAWN_MS),
            None,
            None,
        );
        ctx.summon_at(
            right,
            NEFA_SPAWNER_RIGHT,
            TempSpawn::timed_ooc_or_dead(NEFA_SPAWNER_DESPAWN_MS),
            None,
            None,
        );
    }
}

// ── event_weekly_chromatic_selection + the two rolling spells ───────────────────────────────────
// upstream: blackwing_lair.cpp `ProcessEventId_event_weekly_chromatic_selection` →
// `instance_blackwing_lair::InitiateBreath` / `InitiateDrakonid`, fed by the dummy effects of
// spells 23195 / 23343 (`SpellEffects.cpp`).

/// The four "not a real encounter" data slots that pin the lockout's random choices. upstream:
/// `blackwing_lair.h` `TYPE_CHROMA_LBREATH` / `TYPE_CHROMA_RBREATH` / `TYPE_NEFA_LTUNNEL` /
/// `TYPE_NEFA_RTUNNEL` (9..12, inside `MAX_ENCOUNTER` so they persist with the rest).
const TYPE_CHROMA_LBREATH: u32 = 9;
const TYPE_CHROMA_RBREATH: u32 = 10;
const TYPE_NEFA_LTUNNEL: u32 = 11;
const TYPE_NEFA_RTUNNEL: u32 = 12;

/// The event ids that pin one of the four slots, and what each writes. `None` for an id outside the
/// four ranges. upstream: the `switch (uiEventId)` in `InitiateBreath` / `InitiateDrakonid`.
fn chromatic_selection(event_id: u32) -> Option<(u32, u32)> {
    let pick = |base: u32, table: &[u32; 5]| {
        usize::try_from(event_id - base)
            .ok()
            .and_then(|i| table.get(i).copied())
    };
    match event_id {
        8446..=8450 => pick(8446, &LEFT_BREATHS).map(|spell| (TYPE_CHROMA_LBREATH, spell)),
        8451..=8455 => pick(8451, &RIGHT_BREATHS).map(|spell| (TYPE_CHROMA_RBREATH, spell)),
        8520..=8524 => pick(8520, &DRAKONID_SPAWNERS).map(|npc| (TYPE_NEFA_LTUNNEL, npc)),
        8525..=8529 => pick(8525, &DRAKONID_SPAWNERS).map(|npc| (TYPE_NEFA_RTUNNEL, npc)),
        _ => None,
    }
}

/// Rolls two DIFFERENT indices in `0..5` — the right one free, the left one a non-zero step away.
/// upstream: `rightX = urand(0, 4); leftX = (rightX + urand(1, 4)) % 5;`.
fn roll_distinct_pair() -> (usize, usize) {
    let right = urand(0, 4) as usize;
    let left = (right + urand(1, 4) as usize) % 5;
    (left, right)
}

/// One of the twenty `SEND_EVENT` sub-spells landed: pin its choice on the instance, but only if
/// that slot is still untouched — the first roll of the lockout is the one the raid lives with.
/// upstream: `ProcessEventId_event_weekly_chromatic_selection`.
pub struct WeeklyChromaticSelection {
    /// The event id this binding carries (the registry keys by id, so each gets its own).
    pub event_id: u32,
}

impl EventScript for WeeklyChromaticSelection {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: the `pSource->GetTypeId() == TYPEID_UNIT` gate (the boss self-casts it).
        if !ctx.source().is_any_creature() {
            return;
        }
        let Some((slot, value)) = chromatic_selection(self.event_id) else {
            return;
        };
        // upstream: `if (GetData(...) == NOT_STARTED) SetData(...)`.
        if ctx.map_get_data(slot) == ENCOUNTER_NOT_STARTED {
            ctx.map_set_data(slot, value);
        }
    }
}

/// Spell 23195 "Dragondog Breath Selection": Chromaggus's spawn cast, whose dummy effect picks two
/// different breaths and reports each through its own `SEND_EVENT` sub-spell.
/// upstream: `SpellEffects.cpp` case 23195.
pub struct DragondogBreathSelection;

impl SpellScript for DragondogBreathSelection {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let (left, right) = roll_distinct_pair();
        if let (Some(&l), Some(&r)) = (
            BREATH_SELECTION_LEFT.get(left),
            BREATH_SELECTION_RIGHT.get(right),
        ) {
            ctx.creature_cast_triggered_at_self(caster, l);
            ctx.creature_cast_triggered_at_self(caster, r);
        }
    }
}

/// Spell 23343 "Nefarian Tunnel Selection": the same roll for the two drakonid tunnels.
/// upstream: `SpellEffects.cpp` case 23343.
pub struct NefarianTunnelSelection;

impl SpellScript for NefarianTunnelSelection {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let (left, right) = roll_distinct_pair();
        if let (Some(&l), Some(&r)) = (
            TUNNEL_SELECTION_LEFT.get(left),
            TUNNEL_SELECTION_RIGHT.get(right),
        ) {
            ctx.creature_cast_triggered_at_self(caster, l);
            ctx.creature_cast_triggered_at_self(caster, r);
        }
    }
}

impl CreatureScript for VictorNefariusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VictorNefariusAi::default();
        // The same entry stands in the Blackrock Spire stadium, where none of this applies.
        // upstream: `if (m_creature->GetMapId() != MAP_ID_BWL) return;`.
        if ctx.map_id() != MAP_ID_BWL {
            return;
        }
        // Open the gossip that begins the event (the template carries no npc flags) and make him
        // interactible again after a phase-1 wipe (the evade has already stripped the barrier
        // aura). upstream: `Reset` — `SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`,
        // `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNINTERACTIBLE)`, `SetCombatScriptStatus(false)`.
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: `GossipHello_boss_victor_nefarius`.
        ctx.send_gossip_menu_ids(
            player,
            GOSSIP_TEXT_NEFARIUS_1,
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_ITEM_NEFARIUS_1,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )],
        );
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `GossipSelect_boss_victor_nefarius` — one arm per row action.
        if action == gossip_action::INFO_DEF + 1 {
            ctx.send_gossip_menu_ids(
                player,
                GOSSIP_TEXT_NEFARIUS_2,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_NEFARIUS_2,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 2,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 2 {
            ctx.send_gossip_menu_ids(
                player,
                GOSSIP_TEXT_NEFARIUS_3,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_NEFARIUS_3,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 3,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 3 {
            // upstream: `creature->RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`.
            ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
            ctx.close_gossip(player);
            // "Let the games begin!" — start the intro speech. upstream: `DoStartIntro`.
            if self.intro_ms.is_none() && self.intro_stage == 0 && !self.fighting {
                ctx.script_text(SAY_GAMESBEGIN_1, None);
                self.intro_stage = 1;
                self.intro_ms = Some(4_000);
            }
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_NEFARIAN, ENCOUNTER_FAIL);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The instance has descended Nefarian — Nefarius shadow-blinks away. upstream: the
        // `SPELL_SHADOWBLINK_OUTRO` + forced despawn in the spawn timer.
        if event == EVENT_NEFARIUS_OUTRO {
            let me = ctx.me();
            ctx.despawn_creature_after(me, 1);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The two-beat "games begin" speech, then phase 1 opens.
        if let Some(remaining) = self.intro_ms {
            if remaining <= diff {
                if self.intro_stage == 1 {
                    ctx.script_text(SAY_GAMESBEGIN_2, None);
                    self.intro_stage = 2;
                    self.intro_ms = Some(5_000);
                } else {
                    self.intro_ms = None;
                    self.begin_combat(ctx);
                }
            } else {
                self.intro_ms = Some(remaining - diff);
            }
            return;
        }
        if !self.fighting || ctx.victim().is_none() {
            return;
        }
        // Shadow Bolt on a random raider.
        if self.shadow_bolt_ms <= diff {
            if let Some(t) = ctx.random_player_attacker()
                && ctx.cast(t, SPELL_NEFARIUS_SHADOWBOLT)
            {
                self.shadow_bolt_ms = urand(2_000, 4_000);
            }
        } else {
            self.shadow_bolt_ms -= diff;
        }
        // Fear.
        if self.fear_ms <= diff {
            if let Some(t) = ctx.random_player_attacker()
                && ctx.cast(t, SPELL_NEF_FEAR)
            {
                self.fear_ms = urand(10_000, 20_000);
            }
        } else {
            self.fear_ms -= diff;
        }
        // Shadowbolt Volley (raid-wide).
        if self.volley_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SHADOWBOLT_VOLLEY) {
                self.volley_ms = urand(19_000, 28_000);
            }
        } else {
            self.volley_ms -= diff;
        }
        // Silence.
        if self.silence_ms <= diff {
            if let Some(t) = ctx.random_player_attacker()
                && ctx.cast(t, SPELL_NEF_SILENCE)
            {
                self.silence_ms = urand(14_000, 23_000);
            }
        } else {
            self.silence_ms -= diff;
        }
        // Shadow Command (a mind-control-flavoured curse).
        if self.shadow_command_ms <= diff {
            if let Some(t) = ctx.random_player_attacker()
                && ctx.cast(t, SPELL_SHADOW_COMMAND)
            {
                self.shadow_command_ms = urand(24_000, 30_000);
            }
        } else {
            self.shadow_command_ms -= diff;
        }
        // Shadowblink to another spot around the room. upstream: `NEFARIUS_SHADOW_BLINK`.
        if self.shadow_blink_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SHADOWBLINK) {
                self.shadow_blink_ms = urand(30_000, 40_000);
            }
        } else {
            self.shadow_blink_ms -= diff;
        }
    }
}

// ── The Orb of Domination + Destroy Egg (the possess half of the Razorgore event) ───────────────
// upstream: boss_razorgore.cpp (`npc_blackwing_orb`, `DestroyEgg`, `PossessRazorgore`) + the
// instance's `SetData64(DATA_DRAGON_EGG)` egg counting.

/// Set-data signal: a dragon egg was destroyed (the `DestroyEgg` spell). upstream: `SetData64`.
const DATA_EGG_DESTROYED: u32 = 100;
/// The possess action-bar spells Razorgore's controller drives: Calm Dragonkin (pacifies the egg-room
/// defenders) and Destroy Egg (shatters a dragon egg, counted toward freeing him). The classic DB
/// leaves creature 12435's `CharmedSpellList` at 0, so his script names these spells for the engine
/// each life — there is no list row to load for him. upstream: `SPELL_CALM_DRAGONKIN` /
/// `SPELL_DESTROY_EGG` on Razorgore's possess bar (`GetCharmSpells` → `InitPossessCreateSpells`).
const SPELL_CALM_DRAGONKIN: u32 = 19_872;
const SPELL_DESTROY_EGG: u32 = 19_873;
/// Razorgore's possess bar, in action-bar order. upstream: the `CharmedSpellList` rows by `Position`.
const RAZORGORE_POSSESS_BAR: [u32; 2] = [SPELL_CALM_DRAGONKIN, SPELL_DESTROY_EGG];
/// Get-data query: is the Orb usable (Grethok dead)? upstream: the orb's `GO_FLAG_NO_INTERACT`.
const DATA_ORB_READY: u32 = 101;
/// Possess: 90 s of control over Razorgore, cast by Dragon Orb's dummy. upstream: `SPELL_POSSESS`.
#[cfg(test)]
const SPELL_POSSESS: u32 = 19_832;
/// The possess visual on Razorgore (and the extra damage he takes while controlled), cast by the orb
/// trigger. upstream: `SPELL_POSSESS_VISUAL`.
const SPELL_POSSESS_VISUAL: u32 = 23_014;
/// The shrink the possessed Razorgore casts on himself. upstream: `SPELL_DRAGON_ORB`.
const SPELL_DRAGON_ORB: u32 = 23_021;
/// The lockout the orb's user carries: Dragon Orb (19869) refuses a player who has it. upstream:
/// `SPELL_MIND_EXHAUSTION`.
const SPELL_MIND_EXHAUSTION: u32 = 23_958;
/// The invisible trigger at the orb that casts the possess visual. upstream:
/// `NPC_BLACKWING_ORB_TRIGGER`.
const NPC_BLACKWING_ORB_TRIGGER: u32 = 14_449;
/// Scan range from the orb's user to the orb trigger. upstream: the instance-storage lookup
/// (`GetSingleCreatureFromStorage(NPC_BLACKWING_ORB_TRIGGER)`); the user stands at the orb.
const ORB_TRIGGER_RANGE: f32 = 100.0;

/// The Orb of Domination (177808): locked until Grethok is dead. Once open, the use is the GOOBER's
/// own: the user casts its Dragon Orb (19869), whose dummy has a user free of Mind Exhaustion cast
/// Possess (19832) on Razorgore — 90 s of control, the visual, the shrink and the lockout all ride
/// that spell. upstream: `gameobject_template` 177808 `data10 = 19869`, behind the orb's
/// `GO_FLAG_NO_INTERACT`.
#[derive(Default)]
pub struct OrbOfDomination;

impl GoUseScript for OrbOfDomination {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // Locked until Grethok falls: the use goes nowhere. upstream: the `GO_FLAG_NO_INTERACT`
        // gate.
        // Open: the goober casts Dragon Orb on its user. upstream: `GameObject::Use` (GOOBER).
        ctx.map_get_data(DATA_ORB_READY) == 0
    }
}

/// Possess (19832) on Razorgore: as it lands its caster is exhausted and Razorgore shrinks; as it
/// ends Razorgore drops the possess visual and the shrink. upstream: `boss_razorgore.cpp`
/// `PossessRazorgore::OnApply` (`EFFECT_INDEX_0`), bound by `spell_scripts`
/// (`spell_possess_razorgore`).
pub struct PossessRazorgore;

impl AuraScript for PossessRazorgore {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, eff_index: usize) {
        // upstream: `if (aura->GetEffIndex() == EFFECT_INDEX_0)` — 19832 carries two auras.
        if eff_index != 0 {
            return;
        }
        if !caster.is_empty() {
            ctx.creature_cast_triggered_at_self(caster, SPELL_MIND_EXHAUSTION);
        }
        ctx.cast_triggered_untargeted(SPELL_DRAGON_ORB);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: world_core::scripts::AuraRemoveMode,
        eff_index: usize,
    ) {
        // upstream: the same `EFFECT_INDEX_0` gate.
        if eff_index != 0 {
            return;
        }
        ctx.remove_aura(SPELL_POSSESS_VISUAL);
        ctx.remove_aura(SPELL_DRAGON_ORB);
    }
}

/// Possess's `SEND_EVENT` (8302): the orb trigger casts the possess visual on Razorgore. It
/// consumes the event, so the `dbscripts_on_event` rows do not also run. upstream:
/// `boss_razorgore.cpp` `ProcessEventIdRazorgorePossess` (`event_razorgore_possess`, returning
/// `true`).
pub struct RazorgorePossessEvent;

impl EventScript for RazorgorePossessEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: `if (!source->IsPlayer()) return true;`.
        if !ctx.source().is_player() {
            return;
        }
        if let Some(trigger) = ctx.nearest_creature(NPC_BLACKWING_ORB_TRIGGER, ORB_TRIGGER_RANGE) {
            ctx.creature_cast_triggered(trigger, SPELL_POSSESS_VISUAL);
        }
    }

    fn suppresses_default(&self) -> bool {
        true
    }
}

// ── The Orb of Command (the click-to-enter teleport into Blackwing Lair) ────────────────────────
// upstream: the `Orb of Command` questgiver gameobject (179879, GAMEOBJECT_TYPE_QUESTGIVER) whose
// gossip option casts `SPELL_TELEPORT_TO_BLACKWING_LAIR` (23460) once the player has completed the
// attunement quest `Blackhand's Command` (7761). cmangos/vmangos drive this through gossip_menu 6001
// + a gossip script `SCRIPT_COMMAND_CAST_SPELL 23460`, gated on `CONDITION_QUESTREWARDED 7761`; the
// Rust port has no GO-gossip pipeline, so the identical effect is bound as a native go-use handler.

/// `Blackhand's Command` — the UBRS attunement quest that unlocks the orb. upstream:
/// `QUEST_BLACKHANDS_COMMAND`.
const QUEST_BLACKHANDS_COMMAND: u32 = 7_761;
/// `Teleport to Blackwing Lair DND` — an effect-5 teleport that reads its `spell_target_position`
/// row (map 469, the BWL entrance). upstream: the orb's gossip-script cast spell.
const SPELL_TELEPORT_TO_BLACKWING_LAIR: u32 = 23_460;

/// The Orb of Command at the Blackrock Spire summit: a raider who has finished Blackhand's Command
/// places a hand on the orb and is teleported into Blackwing Lair. upstream: gameobject 179879's
/// gossip option → `CastSpell(23460)`, gated on the attunement quest being rewarded.
#[derive(Default)]
pub struct OrbOfCommand;

impl GoUseScript for OrbOfCommand {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // The teleport option only exists once the attunement quest is rewarded; an unattuned
        // click does nothing. upstream: gossip_menu_option 6001's CONDITION_QUESTREWARDED gate.
        if !ctx.quest_rewarded(player, QUEST_BLACKHANDS_COMMAND) {
            return false;
        }
        // The player casts the DB teleport on themselves — its spell_target_position row lands them
        // at the BWL entrance (map 469). upstream: the gossip SCRIPT_COMMAND_CAST_SPELL 23460.
        ctx.player_cast(SPELL_TELEPORT_TO_BLACKWING_LAIR, player);
        true
    }
}

/// Each Destroy Egg the possessed Razorgore lands tells the instance one more egg is gone; when the
/// last falls, Razorgore is freed. upstream: the `DestroyEgg` spell script's `SetData64`.
#[derive(Default)]
pub struct DestroyEgg;

impl SpellScript for DestroyEgg {
    fn on_effect_execute(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // Upstream's hook is `OnEffectExecute`, heard by both effects: effect 0's
        // `ACTIVATE_OBJECT` once per egg it resolved, with that egg as the cast's object target,
        // and effect 1's dummy at a *location* target, run targetless with no object at all.
        // It opens with `GameObject* target = spell->GetGOTarget(); if (!target) return;` and then
        // counts THAT egg (`SetData64(DATA_DRAGON_EGG, target->GetObjectGuid())`). The gate is
        // load-bearing, not defensive: the dummy's execution has no object, and the spell's 10-yard
        // `ACTIVATE_OBJECT` reach means a cast fired away from the clutch resolves no egg at all.
        // Counting unconditionally turned the tally into a cast counter, so a controller who never
        // flew Razorgore over an egg could still end the phase.
        // upstream: boss_razorgore.cpp `DestroyEgg::OnEffectExecute` (:228-253)
        let Some(_egg) = ctx.spell_gameobject_target() else {
            return;
        };
        ctx.map_set_data(DATA_EGG_DESTROYED, 1);
    }
}

const NPC_ORB_DOMINATION: u32 = 14_453;
const EMOTE_ORB_SHUT_OFF: i32 = -1_469_035;
const EVENT_ORB_SHUT_OFF_SUMMONED: u32 = 1;
const SPELL_EXPLODE_ORB: u32 = 20_037;
const SPELL_EXPLODE_ORB_EFFECT: u32 = 20_038;

/// The invisible room orb converts Razorgore's wipe fireball into the lethal room explosion.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackwing_lair`/
/// `boss_razorgore.cpp` [`npc_blackwing_orbAI::SpellHit`].
pub struct BlackwingOrbAi;

impl CreatureScript for BlackwingOrbAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        if spell != SPELL_RAZORGORE_ROOM_EXPLOSION {
            return;
        }
        if let Some((x, y, z, orientation)) = ctx.unit_position(ctx.me()) {
            let me = ctx.me();
            ctx.summon_at(
                NPC_ORB_DOMINATION,
                (x, y, z, orientation),
                TempSpawn::timed(5_000),
                None,
                Some((me, EVENT_ORB_SHUT_OFF_SUMMONED)),
            );
        }
        // upstream: `m_creature->CastSpell(m_creature, SPELL_EXPLODE_ORB,
        // TRIGGERED_IGNORE_UNATTACKABLE_FLAG)` — an untriggered cast (the flag only sets
        // `m_ignoreUnattackableTarget`, which classic never reads).
        let me = ctx.me();
        ctx.creature_cast_at_self(me, SPELL_EXPLODE_ORB);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        if event == EVENT_ORB_SHUT_OFF_SUMMONED {
            ctx.creature_text(sender, EMOTE_ORB_SHUT_OFF, None);
        }
    }
}

/// Explode Orb (20037): every struck unit self-casts the actual explosion effect (20038).
/// upstream: classic/src/game/Spells/SpellEffects.cpp [`Spell::EffectDummy`] case 20037.
pub struct ExplodeOrb;

impl SpellScript for ExplodeOrb {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // Upstream names the struck unit (`unitTarget->CastSpell(unitTarget, 20038, …)`), which
        // makes `CheckCast` refuse the exclude-caster Explosion; cast at no unit it goes off.
        // UPSTREAM_BUGS.md (Explode Orb's struck units cast their exclude-caster Explosion at
        // themselves).
        let target = ctx.me();
        ctx.creature_cast_triggered_untargeted(target, SPELL_EXPLODE_ORB_EFFECT);
    }
}

const RAZORGORE_EXPLOSION_ENTRIES: [u32; 6] = [
    NPC_GRETHOK_CONTROLLER,
    14_456, // Blackwing Guardsman
    NPC_BLACKWING_LEGIONNAIRE,
    NPC_BLACKWING_MAGE,
    NPC_DRAGONSPAWN,
    NPC_RAZORGORE,
];

/// Limits Razorgore's room explosion to players and egg-room encounter creatures. upstream:
/// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackwing_lair/boss_razorgore.cpp`
/// [`ExplosionRazorgore::OnCheckTarget`].
pub struct ExplosionRazorgore;

impl SpellScript for ExplosionRazorgore {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        let target = ctx.me();
        target.is_player() || RAZORGORE_EXPLOSION_ENTRIES.contains(&ctx.unit_entry(target))
    }
}

// ── instance_blackwing_lair (the door / encounter backbone + Nefarian spawn + Razorgore event) ──
// upstream: blackwing_lair.cpp. This is the structural coordination that ties the ported bosses
// together: encounter-state tracking, the main-gate open/close, the per-encounter exit doors, and
// the drakonid-count → Nefarian spawn (+ dismissing Victor Nefarius). The drakonid spawners are
// opened by the Nefarius intro event; they flood the room with drakonid (their summon cadence is
// their DB template's). The Razorgore orb/egg/defender-wave intro event + its 30 s wipe-reset and the
// 5-hour Scepter of the Shifting Sands quest are the remaining BWL event subsystems.

const MAX_ENCOUNTER_BWL: usize = 13;

const GO_DOOR_RAZORGORE_ENTER: u32 = 176_964;
const GO_DOOR_RAZORGORE_EXIT: u32 = 176_965;
const GO_DOOR_NEFARIAN: u32 = 176_966;
const GO_DOOR_CHROMAGGUS_EXIT: u32 = 179_117;
const GO_DOOR_VAELASTRASZ: u32 = 179_364;
const GO_DOOR_LASHLAYER: u32 = 179_365;
/// The bone piles a dying phase-2 drakonid leaves behind (Nefarian raises Bone Constructs from
/// them); a full stage cleanup sweeps the leftovers. upstream: `GO_DRAKONID_BONES`.
const GO_DRAKONID_BONES: u32 = 179_804;

const NPC_RAZORGORE: u32 = 12_435;
const NPC_VAELASTRASZ: u32 = 13_020;
const NPC_NEFARIAN: u32 = 11_583;
const NPC_GRETHOK_CONTROLLER: u32 = 12_557;
/// The five tunnel colours + the chromatic. upstream: the `NPC_*_DRAKONID` set.
const DRAKONID_ENTRIES: [u32; 6] = [14_261, 14_262, 14_263, 14_264, 14_265, 14_302];
/// Drakonids the raid must fell before Nefarian descends. upstream: `MAX_DRAKONID_SUMMONS`.
const MAX_DRAKONID_SUMMONS: u32 = 42;
/// Nefarian's descent point + the 5 s beat after phase 1 ends. upstream: `aNefarianLocs[2]` + the
/// `m_uiNefarianSpawnTimer`.
const NEFARIAN_SPAWN: Position = Position {
    map: 469,
    zone: 0,
    x: -7348.849,
    y: -1495.134,
    z: 552.515_2,
    orientation: 1.798,
};
const NEFARIAN_SPAWN_DELAY_MS: u32 = 5_000;
/// Lord Victor Nefarius — stored so the instance can dismiss him when Nefarian descends. upstream:
/// `NPC_LORD_VICTOR_NEFARIUS`.
const NPC_LORD_VICTOR_NEFARIUS: u32 = 10_162;
/// Notify code: the instance tells Nefarius to vanish as Nefarian descends. upstream: the
/// `SPELL_SHADOWBLINK_OUTRO` + despawn in the spawn timer.
const EVENT_NEFARIUS_OUTRO: u32 = 1;

/// The egg-room defenders the generators spew + the generators + the eggs. upstream: the
/// `NPC_*`/`GO_BLACK_DRAGON_EGG` set.
const NPC_BLACKWING_LEGIONNAIRE: u32 = 12_416;
const NPC_BLACKWING_MAGE: u32 = 12_420;
const NPC_DRAGONSPAWN: u32 = 12_422;
const NPC_MONSTER_GENERATOR: u32 = 12_434;
const GO_BLACK_DRAGON_EGG: u32 = 177_807;
/// The Orb of Domination — using it possesses Razorgore. upstream: `GO_ORB_OF_DOMINATION`.
const GO_ORB_OF_DOMINATION: u32 = 177_808;
/// Client-side "cannot interact" gate; while set the client greys the object out and never sends
/// `CMSG_GAMEOBJECT_USE`. upstream: SharedDefines.h [`GO_FLAG_NO_INTERACT`].
const GO_FLAG_NO_INTERACT: u32 = 0x0000_0010;
/// Defenders per wave, and the two NPC-type caps. upstream: `MAX_EGGS_DEFENDERS` /
/// `MAX_DRAGONSPAWN` / `MAX_BLACKWING_DEFENDER`.
const MAX_EGGS_DEFENDERS: usize = 4;
/// How long a slain defender's corpse lingers. upstream: `OnCreatureRespawn`'s
/// `SetCorpseDelay(5)` for a Monster Generator's spawn.
const DEFENDER_CORPSE_MS: u32 = 5_000;
const MAX_DRAGONSPAWN: u32 = 12;
const MAX_BLACKWING_DEFENDER: u32 = 40;
/// First wave 40 s after the pull, then a wave every 15 s. upstream: the `m_uiDefenseTimer` cadence.
const RAZORGORE_DEFENSE_FIRST_MS: u32 = 40_000;
const RAZORGORE_DEFENSE_MS: u32 = 15_000;
/// The wipe-reset delay (respawn Razorgore + the eggs). upstream: `m_uiResetTimer = 30000`.
const RAZORGORE_RESET_MS: u32 = 30_000;

/// The Scepter of the Shifting Sands quest slot. upstream: `TYPE_QUEST_SCEPTER`.
const TYPE_QUEST_SCEPTER: u32 = 8;
/// Lord Victor Nefarius's taunts over the 5-hour Scepter quest timer. upstream: `YELL_REDSHARD_*` /
/// `EMOTE_REDSHARD_*`.
const YELL_REDSHARD_TAUNT_1: i32 = -1_469_036;
const YELL_REDSHARD_TAUNT_2: i32 = -1_469_037;
const YELL_REDSHARD_TAUNT_3: i32 = -1_469_039;
const YELL_REDSHARD_TAUNT_4: i32 = -1_469_040;
const YELL_REDSHARD_TAUNT_5: i32 = -1_469_041;
const YELL_REDSHARD_TAUNT_6: i32 = -1_469_042;
const YELL_REDSHARD_TAUNT_7: i32 = -1_469_043;
const EMOTE_REDSHARD_TAUNT_1: i32 = -1_469_038;
const EMOTE_REDSHARD_TAUNT_2: i32 = -1_469_044;
/// The Scepter taunt cadence: a 2 s opener, then 2 h / 2 h / 30 m / 30 m to failure. upstream: the
/// `m_uiScepterEpicTimer` steps.
const SCEPTER_START_MS: u32 = 2_000;
const SCEPTER_TWO_HOURS_MS: u32 = 2 * 60 * 60 * 1_000;
const SCEPTER_THIRTY_MIN_MS: u32 = 30 * 60 * 1_000;

/// upstream: `instance_blackwing_lair` (the backbone). Tracks the 13 encounter slots, keeps the main
/// gate shut while an event runs, opens each wing's exit door as its boss falls, runs the Razorgore
/// egg-event defender waves (and its wipe-reset), and — once enough drakonid are slain during the
/// Nefarian event — descends Nefarian after a short beat and dismisses Lord Victor Nefarius.
#[derive(Default)]
pub struct InstanceBlackwingLair {
    encounter: [u32; MAX_ENCOUNTER_BWL],
    /// Whether the Razorgore-room entrance gate stands open. upstream: `m_bIsMainGateOpen` (starts open).
    gate_closed: bool,
    /// Drakonid felled during the Nefarian event. upstream: `m_uiDeadDrakonidsCount`.
    dead_drakonids: u32,
    /// The live drakonid tunnel spawners, despawned as phase 2 opens. upstream:
    /// `m_lDrakonidSpawnerGuids`.
    drakonid_spawners: Vec<ObjectGuid>,
    /// The drakonids the spawners flooded the room with, cleaned up on a wipe. upstream:
    /// `m_drakonids`.
    drakonids: Vec<ObjectGuid>,
    /// Lord Victor Nefarius's world-spawn guid (dismissed when Nefarian descends). upstream:
    /// `m_npcEntryGuidStore` (its `!IsTemporarySummon()` gate keeps the Vael-intro summon out).
    nefarius: Option<ObjectGuid>,
    /// Whether the descent dismissed Nefarius, so a phase-2 wipe knows to respawn him. upstream:
    /// `Creature::IsDespawned` on the stored Nefarius.
    nefarius_dismissed: bool,
    /// Vaelastrasz's guid (notified to run the corruption intro). upstream: `m_npcEntryGuidStore`.
    vaelastrasz: Option<ObjectGuid>,
    /// Razorgore's guid (respawned on a wipe-reset). upstream: `m_npcEntryGuidStore`.
    razorgore: Option<ObjectGuid>,
    /// The egg-defender generator spawn points. upstream: `m_vGeneratorGuids`.
    generators: Vec<Position>,
    /// Live counts gating each wave's roll. upstream: `m_uiDragonspawnCount`/`m_uiBlackwingDefCount`.
    dragonspawn_count: u32,
    defender_count: u32,
    /// Live egg-room defenders, so a FAIL/success can dismiss them. upstream: `m_lDefendersGuids`.
    defenders: Vec<ObjectGuid>,
    /// Dragon eggs in the room (a set — unlike upstream's one-shot `OnObjectCreate`, the engine
    /// refires `on_object_create` on every respawn, so registration must be idempotent), and how
    /// many the possessed Razorgore has destroyed. upstream: `m_lDragonEggsGuids` / `m_lUsedEggsGuids`.
    dragon_eggs: HashSet<ObjectGuid>,
    eggs_destroyed: u32,
    /// Whether the Orb of Domination is usable (Grethok dead). upstream: the orb's `GO_FLAG_NO_INTERACT`.
    orb_ready: bool,
    /// The Scepter quest taunt timer + which taunt is next. upstream: `m_uiScepterEpicTimer` /
    /// `m_uiScepterQuestStep`.
    scepter_ms: Option<u32>,
    scepter_step: u8,
    /// Pending next defender wave while the egg event runs. upstream: `m_uiDefenseTimer`.
    defense_ms: Option<u32>,
    /// Pending wipe-reset respawn. upstream: `m_uiResetTimer`.
    razorgore_reset_ms: Option<u32>,
    /// Pending Nefarian descent. upstream: `m_uiNefarianSpawnTimer`.
    nefarian_spawn_ms: Option<u32>,
    /// The Suppression Devices in the Broodlord corridor, each with its own fume/rearm clocks.
    /// upstream: each device's `go_ai_suppression`.
    suppression_devices: Vec<SuppressionDevice>,
    pending: Vec<MapEffect>,
}

impl InstanceBlackwingLair {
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

    /// Spews a wave of four defenders from random generators, honouring the dragonspawn/defender
    /// caps. upstream: the `m_uiDefenseTimer` block of `Update`.
    fn spawn_defenders(&mut self) {
        if self.generators.is_empty() {
            return;
        }
        let mut points = self.generators.clone();
        points.shuffle(&mut rand::rng());
        for &position in points.iter().take(MAX_EGGS_DEFENDERS) {
            // If every dragonspawn is already out, only roll orcs. upstream: the `uiMaxRange` clamp.
            let max_roll = if self.dragonspawn_count < MAX_DRAGONSPAWN {
                3
            } else {
                1
            };
            // The counts themselves tick up in `on_creature_create` as each summon lands.
            // upstream: `OnCreatureCreate`'s `m_uiDragonspawnCount++`/`m_uiBlackwingDefCount++`.
            let entry = match rand::rng().random_range(0..=max_roll) {
                0 if self.defender_count < MAX_BLACKWING_DEFENDER => {
                    Some(NPC_BLACKWING_LEGIONNAIRE)
                }
                1 if self.defender_count < MAX_BLACKWING_DEFENDER => Some(NPC_BLACKWING_MAGE),
                2 | 3 => Some(NPC_DRAGONSPAWN),
                _ => None,
            };
            // Every generator spawn charges the raid as it lands, carries no loot, and its corpse
            // is gone 5 s after it dies. upstream: `OnCreatureRespawn`'s
            // `GetSpawnerGuid().GetEntry() == NPC_MONSTER_GENERATOR` arm.
            if let Some(entry) = entry {
                self.pending.push(MapEffect::SummonZoneCombatant {
                    entry,
                    position,
                    corpse_ms: DEFENDER_CORPSE_MS,
                    no_loot: true,
                });
            }
        }
    }

    /// The main gate shuts whenever an event begins and re-opens once nothing is running, so a wiped
    /// raid is not locked out. upstream: the gate block atop `SetData`.
    fn update_main_gate(&mut self, kind: u32, value: u32) {
        if !self.gate_closed && (value == ENCOUNTER_IN_PROGRESS || value == ENCOUNTER_SPECIAL) {
            self.door(GO_DOOR_RAZORGORE_ENTER);
            self.gate_closed = true;
        } else if self.gate_closed && (value == ENCOUNTER_FAIL || value == ENCOUNTER_DONE) {
            let busy = (0..TYPE_NEFARIAN).any(|i| {
                i != kind
                    && (self.slot(i) == ENCOUNTER_IN_PROGRESS || self.slot(i) == ENCOUNTER_SPECIAL)
            });
            if !busy {
                self.door(GO_DOOR_RAZORGORE_ENTER);
                self.gate_closed = false;
            }
        }
    }

    /// Tears down the Nefarian event's stage: the drakonid tunnel spawners always (phase 2 must
    /// stop the flood); a `full` cleanup (a FAIL) also despawns the leftover drakonids, zeroes the
    /// dead-drakonid tally, and — if the descent dismissed him — respawns Lord Victor Nefarius, so
    /// the gossip that restarts the event returns. upstream: `CleanupNefarianStage`.
    fn cleanup_nefarian_stage(&mut self, full: bool) {
        for spawner in self.drakonid_spawners.drain(..) {
            self.pending.push(MapEffect::ForcedDespawnCreature(spawner));
        }
        // Stop here if we are only moving from phase 1 to phase 2. upstream: the `!fullCleanup` return.
        if !full {
            return;
        }
        self.dead_drakonids = 0;
        for drakonid in self.drakonids.drain(..) {
            self.pending
                .push(MapEffect::ForcedDespawnCreature(drakonid));
        }
        // The leftover Drakonid Bones piles are swept off the floor. upstream: the
        // `m_lDrakonidBonesGuids` loop's `SetLootState(GO_JUST_DEACTIVATED)`.
        self.pending.push(MapEffect::DespawnGameObject {
            entry: GO_DRAKONID_BONES,
        });
        if self.nefarius_dismissed
            && let Some(nefarius) = self.nefarius
        {
            // Respawn Nefarius after a phase-2 wipe. upstream: the `IsDespawned()` → `Respawn()`.
            self.pending.push(MapEffect::RespawnCreature(nefarius));
            self.nefarius_dismissed = false;
        }
    }
}

impl InstanceBlackwingLair {
    /// A dragon egg fell to the possessed Razorgore; when the last is gone, free him to fight.
    /// upstream: `SetData64(DATA_DRAGON_EGG)`'s all-eggs-destroyed branch.
    fn egg_destroyed(&mut self) {
        self.eggs_destroyed += 1;
        if !self.dragon_eggs.is_empty() && self.eggs_destroyed as usize >= self.dragon_eggs.len() {
            // Stop the waves and free Razorgore. upstream: `SetData(TYPE_RAZORGORE, SPECIAL)` +
            // the `AI_EVENT_CUSTOM_A` release.
            self.store(TYPE_RAZORGORE, ENCOUNTER_SPECIAL);
            self.defense_ms = None;
            // The orb shuts off. upstream: `DoToggleGameObjectFlags(GO_ORB_OF_DOMINATION,
            // GO_FLAG_NO_INTERACT, true)`.
            self.orb_ready = false;
            self.pending.push(MapEffect::SetGameObjectFlag {
                entry: GO_ORB_OF_DOMINATION,
                flag: GO_FLAG_NO_INTERACT,
                on: true,
            });
            if let Some(razorgore) = self.razorgore {
                self.pending.push(MapEffect::NotifyCreature {
                    target: razorgore,
                    sender: ObjectGuid::EMPTY,
                    event: EVENT_RAZORGORE_RELEASE,
                });
            }
            // The defenders flee: every one breaks off combat and runs home, then despawns 10 s
            // later, and the counts reset. `ForcedDespawn(delay)` upstream only queues the despawn
            // event — the disengage is the separate `EnterEvadeMode()` call ahead of it. upstream:
            // the `EnterEvadeMode` + `ForcedDespawn(10000)` loop over `m_lDefendersGuids`.
            for &defender in &self.defenders {
                self.pending.push(MapEffect::EvadeCreature(defender));
                self.pending.push(MapEffect::DespawnCreatureAfter {
                    guid: defender,
                    delay_ms: 10_000,
                });
            }
            self.defender_count = 0;
            self.dragonspawn_count = 0;
        }
    }
}

impl InstanceBlackwingLair {
    /// Nefarius taunts the instance over the Scepter quest. upstream:
    /// `DoOrSimulateScriptTextForThisInstance(text, NPC_LORD_VICTOR_NEFARIUS)`.
    fn nefarius_yell(&mut self, text_id: i32) {
        self.pending.push(MapEffect::MonsterScriptText {
            entry: NPC_LORD_VICTOR_NEFARIUS,
            text_id,
        });
    }

    /// One step of the 5-hour Scepter of the Shifting Sands taunt timer; the last step fails the
    /// quest. upstream: the `m_uiScepterEpicTimer` switch in `Update`.
    fn run_scepter_step(&mut self) {
        match self.scepter_step {
            0 => {
                self.nefarius_yell(YELL_REDSHARD_TAUNT_1);
                self.scepter_ms = Some(SCEPTER_TWO_HOURS_MS);
            }
            1 => {
                if rand::rng().random_range(0..2) == 0 {
                    self.nefarius_yell(YELL_REDSHARD_TAUNT_2);
                    self.nefarius_yell(EMOTE_REDSHARD_TAUNT_1);
                } else {
                    self.nefarius_yell(YELL_REDSHARD_TAUNT_3);
                }
                self.scepter_ms = Some(SCEPTER_TWO_HOURS_MS);
            }
            2 => {
                self.nefarius_yell(if rand::rng().random_range(0..2) == 0 {
                    YELL_REDSHARD_TAUNT_4
                } else {
                    YELL_REDSHARD_TAUNT_5
                });
                self.scepter_ms = Some(SCEPTER_THIRTY_MIN_MS);
            }
            3 => {
                self.nefarius_yell(YELL_REDSHARD_TAUNT_6);
                self.scepter_ms = Some(SCEPTER_THIRTY_MIN_MS);
            }
            _ => {
                // Time's up — the quest fails; Nefarius gloats if the Nefarian fight never started.
                self.store(TYPE_QUEST_SCEPTER, ENCOUNTER_FAIL);
                if self.slot(TYPE_NEFARIAN) == ENCOUNTER_NOT_STARTED {
                    self.nefarius_yell(EMOTE_REDSHARD_TAUNT_2);
                    self.nefarius_yell(YELL_REDSHARD_TAUNT_7);
                }
                self.scepter_ms = None;
            }
        }
        self.scepter_step += 1;
    }
}

impl MapScript for InstanceBlackwingLair {
    /// upstream: `instance_blackwing_lair::IsEncounterInProgress` — any slot `IN_PROGRESS`.
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter.contains(&ENCOUNTER_IN_PROGRESS)
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        // The possessed Razorgore destroying an egg. upstream: `SetData64(DATA_DRAGON_EGG)`.
        if kind == DATA_EGG_DESTROYED {
            self.egg_destroyed();
            return;
        }
        self.update_main_gate(kind, value);
        match kind {
            TYPE_RAZORGORE => {
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_DOOR_RAZORGORE_EXIT);
                } else if value == ENCOUNTER_IN_PROGRESS {
                    // The egg event begins — the first defender wave is 40 s out. upstream: the
                    // `OnCreatureEnterCombat` `m_uiDefenseTimer = 40000`.
                    self.defense_ms = Some(RAZORGORE_DEFENSE_FIRST_MS);
                } else if value == ENCOUNTER_FAIL {
                    // Wipe: stop the waves and schedule the 30 s reset. Razorgore's fail hook has
                    // already cast the room explosion and scheduled his 5 s despawn. upstream: the FAIL arm.
                    self.defense_ms = None;
                    self.razorgore_reset_ms = Some(RAZORGORE_RESET_MS);
                    // The orb locks again until Grethok (who respawns) is re-slain. upstream:
                    // `DoToggleGameObjectFlags(GO_ORB_OF_DOMINATION, GO_FLAG_NO_INTERACT, true)`.
                    self.orb_ready = false;
                    self.pending.push(MapEffect::SetGameObjectFlag {
                        entry: GO_ORB_OF_DOMINATION,
                        flag: GO_FLAG_NO_INTERACT,
                        on: true,
                    });
                    // Dismiss the live defenders and reset the whole egg tally so the retry
                    // starts clean. upstream: the `ForcedDespawn` loop over `m_lDefendersGuids` +
                    // `m_lUsedEggsGuids.clear()` + zeroing both counts.
                    for defender in self.defenders.drain(..) {
                        self.pending
                            .push(MapEffect::ForcedDespawnCreature(defender));
                    }
                    self.eggs_destroyed = 0;
                    self.dragonspawn_count = 0;
                    self.defender_count = 0;
                }
            }
            TYPE_VAELASTRASZ => {
                self.store(kind, value);
                // Seal the way back to the first room unless this is the gossip-intro SPECIAL.
                if value != ENCOUNTER_SPECIAL {
                    self.door(GO_DOOR_RAZORGORE_EXIT);
                }
                if value == ENCOUNTER_DONE {
                    self.door(GO_DOOR_VAELASTRASZ);
                }
            }
            TYPE_LASHLAYER => {
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_DOOR_LASHLAYER);
                }
            }
            TYPE_CHROMAGGUS => {
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_DOOR_CHROMAGGUS_EXIT);
                }
            }
            TYPE_NEFARIAN => {
                // Nefarian falling inside the Scepter window completes the epic-quest step —
                // checked ahead of the dedup, like upstream. upstream: the `TYPE_QUEST_SCEPTER`
                // coupling atop the `TYPE_NEFARIAN` case.
                if value == ENCOUNTER_DONE && self.slot(TYPE_QUEST_SCEPTER) == ENCOUNTER_IN_PROGRESS
                {
                    self.set_data(TYPE_QUEST_SCEPTER, ENCOUNTER_DONE);
                }
                if self.slot(kind) == value {
                    return;
                }
                if value == ENCOUNTER_SPECIAL {
                    // Phase 1 over (enough drakonid down): the tunnel spawners stop flooding the
                    // room and Nefarian descends 5 s later. upstream: the `m_uiNefarianSpawnTimer`
                    // + `CleanupNefarianStage(false)`.
                    self.store(kind, value);
                    self.nefarian_spawn_ms = Some(NEFARIAN_SPAWN_DELAY_MS);
                    self.cleanup_nefarian_stage(false);
                    return;
                }
                if value == ENCOUNTER_FAIL {
                    // A wipe unwinds the whole stage so the gossip can restart the event.
                    // upstream: `CleanupNefarianStage(true)`.
                    self.cleanup_nefarian_stage(true);
                }
                self.store(kind, value);
                self.door(GO_DOOR_NEFARIAN);
            }
            TYPE_QUEST_SCEPTER => {
                self.store(kind, value);
                // The 5-hour taunt clock starts on quest acceptance and stops once it is turned in.
                // upstream: the `m_uiScepterEpicTimer` start/stop.
                if value == ENCOUNTER_IN_PROGRESS {
                    self.scepter_ms = Some(SCEPTER_START_MS);
                    self.scepter_step = 0;
                } else if value == ENCOUNTER_DONE {
                    self.scepter_ms = None;
                }
            }
            // Firemaw/Ebonroc/Flamegor + the breath/tunnel storage slots.
            _ => self.store(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        // Is the Orb of Domination usable (Grethok dead)? upstream: the orb-flag query.
        if kind == DATA_ORB_READY {
            return u32::from(self.orb_ready);
        }
        self.slot(kind)
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        match entry {
            NPC_LORD_VICTOR_NEFARIUS => {
                // Only the world spawn is stored — the Vael-intro Nefarius is a 25 s cinematic
                // temp summon that must not clobber it. The hook refires with the same guid when
                // he respawns after a phase-2 wipe, clearing the dismissed flag. upstream:
                // `OnCreatureCreate`'s `!pCreature->IsTemporarySummon()` gate.
                if self.nefarius.is_none() || self.nefarius == Some(guid) {
                    self.nefarius = Some(guid);
                    self.nefarius_dismissed = false;
                }
            }
            NPC_VAELASTRASZ => self.vaelastrasz = Some(guid),
            NPC_RAZORGORE => self.razorgore = Some(guid),
            // Nefarian exists only as the event's summon, made an active object so his fly-in runs
            // with nobody in sight of it. upstream: `nefarius->SummonCreature(NPC_NEFARIAN, …,
            // TEMPSPAWN_DEAD_DESPAWN, 0, true)`.
            NPC_NEFARIAN => self.pending.push(MapEffect::MakeActiveObject(guid)),
            NPC_MONSTER_GENERATOR => self.generators.push(position),
            // The Nefarian-event actors, tracked for the stage cleanup. upstream:
            // `m_lDrakonidSpawnerGuids` / `m_drakonids`.
            _ if DRAKONID_SPAWNERS.contains(&entry) => self.drakonid_spawners.push(guid),
            _ if DRAKONID_ENTRIES.contains(&entry) => self.drakonids.push(guid),
            // Each egg-room defender landing bumps its type's cap count and is tracked for the
            // FAIL/success dismissal. upstream: `OnCreatureCreate`'s defender arm.
            NPC_BLACKWING_LEGIONNAIRE | NPC_BLACKWING_MAGE | NPC_DRAGONSPAWN => {
                if entry == NPC_DRAGONSPAWN {
                    self.dragonspawn_count += 1;
                } else {
                    self.defender_count += 1;
                }
                self.defenders.push(guid);
            }
            _ => {}
        }
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // upstream: `AreaTrigger_at_vaelastrasz` — `if (pPlayer->IsGameMaster() || pPlayer->IsDead())
        // return false;`.
        if !player.living_non_gm() {
            return;
        }
        // A living player reaching Vaelastrasz's room starts the Nefarius corruption intro
        // (once — the AI's first act is raising this slot to SPECIAL). upstream:
        // `AreaTrigger_at_vaelastrasz` → `boss_vaelastraszAI::BeginIntro`.
        if trigger == AREATRIGGER_VAEL_INTRO
            && self.slot(TYPE_VAELASTRASZ) == ENCOUNTER_NOT_STARTED
            && let Some(vaelastrasz) = self.vaelastrasz
        {
            self.pending.push(MapEffect::NotifyCreature {
                target: vaelastrasz,
                sender: ObjectGuid::EMPTY,
                event: EVENT_VAEL_BEGIN_INTRO,
            });
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, _guid: ObjectGuid) {
        // Pulling Grethok the Controller begins the Razorgore egg event; the 40 s first-wave
        // timer rides the IN_PROGRESS arm of `set_data`. upstream: `OnCreatureEnterCombat` →
        // `SetData(TYPE_RAZORGORE, IN_PROGRESS)` + `m_uiDefenseTimer = 40000`.
        if entry == NPC_GRETHOK_CONTROLLER {
            self.set_data(TYPE_RAZORGORE, ENCOUNTER_IN_PROGRESS);
        }
    }

    fn on_object_create(&mut self, entry: u32, guid: ObjectGuid) {
        // Register the dragon eggs so the possess phase knows when the last is gone (a set:
        // the wipe-reset respawn refires this hook for the same guids). upstream:
        // `m_lDragonEggsGuids`.
        if entry == GO_BLACK_DRAGON_EGG {
            self.dragon_eggs.insert(guid);
        }
        // Track the Broodlord-corridor Suppression Devices, each on its own staggered fume clock
        // — unless Broodlord is already done at (re)load, in which case the devices are swept off
        // the corridor outright (the entry sweep is queued once; it despawns every live device).
        // upstream: `OnObjectCreate` — `SetLootState(GO_JUST_DEACTIVATED)` when
        // `GetData(TYPE_LASHLAYER) == DONE`, else the `go_ai_suppression` fume timer.
        if entry == GO_SUPPRESSION_DEVICE {
            if self.slot(TYPE_LASHLAYER) == ENCOUNTER_DONE {
                let sweep = MapEffect::DespawnGameObject {
                    entry: GO_SUPPRESSION_DEVICE,
                };
                if !self.pending.contains(&sweep) {
                    self.pending.push(sweep);
                }
            } else if !self
                .suppression_devices
                .iter()
                .any(|device| device.guid == guid)
            {
                self.suppression_devices
                    .push(SuppressionDevice::armed(guid));
            }
        }
        // On relog, the exit doors stand open if their wing is already cleared. upstream: the
        // `GO_STATE_ACTIVE` checks in `OnObjectCreate`.
        let already_done = match entry {
            GO_DOOR_RAZORGORE_EXIT => self.slot(TYPE_RAZORGORE) == ENCOUNTER_DONE,
            GO_DOOR_VAELASTRASZ => self.slot(TYPE_VAELASTRASZ) == ENCOUNTER_DONE,
            GO_DOOR_LASHLAYER => self.slot(TYPE_LASHLAYER) == ENCOUNTER_DONE,
            GO_DOOR_CHROMAGGUS_EXIT => self.slot(TYPE_CHROMAGGUS) == ENCOUNTER_DONE,
            _ => false,
        };
        if already_done {
            self.door(entry);
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        if entry == NPC_RAZORGORE {
            // Only his last-phase death wins the event. upstream: `OnCreatureDeath`'s SPECIAL check.
            if self.slot(TYPE_RAZORGORE) == ENCOUNTER_SPECIAL {
                self.set_data(TYPE_RAZORGORE, ENCOUNTER_DONE);
            }
        } else if DRAKONID_ENTRIES.contains(&entry) {
            self.dead_drakonids += 1;
            if self.dead_drakonids >= MAX_DRAKONID_SUMMONS
                && self.slot(TYPE_NEFARIAN) == ENCOUNTER_IN_PROGRESS
            {
                self.set_data(TYPE_NEFARIAN, ENCOUNTER_SPECIAL);
            }
        } else if entry == NPC_BLACKWING_LEGIONNAIRE || entry == NPC_BLACKWING_MAGE {
            self.defender_count = self.defender_count.saturating_sub(1);
        } else if entry == NPC_DRAGONSPAWN {
            self.dragonspawn_count = self.dragonspawn_count.saturating_sub(1);
        } else if entry == NPC_GRETHOK_CONTROLLER {
            // The orb keeper is dead — a raider may now seize the orb. upstream: `OnCreatureDeath`
            // clears the orb's `GO_FLAG_NO_INTERACT` via
            // `DoToggleGameObjectFlags(GO_ORB_OF_DOMINATION, GO_FLAG_NO_INTERACT, false)`. Without
            // physically clearing the flag the client greys the orb out and never sends
            // `CMSG_GAMEOBJECT_USE`, so the possess path never runs; `orb_ready` is the server gate.
            self.orb_ready = true;
            self.pending.push(MapEffect::SetGameObjectFlag {
                entry: GO_ORB_OF_DOMINATION,
                flag: GO_FLAG_NO_INTERACT,
                on: false,
            });
        }
    }

    fn update(&mut self, diff: u32) {
        // The Scepter of the Shifting Sands taunt clock. upstream: the `m_uiScepterEpicTimer` block.
        if let Some(remaining) = self.scepter_ms {
            if remaining <= diff {
                self.run_scepter_step();
            } else {
                self.scepter_ms = Some(remaining - diff);
            }
        }
        // Razorgore egg-event defender waves (only while the event runs). upstream: the
        // `m_uiDefenseTimer` block.
        if self.slot(TYPE_RAZORGORE) == ENCOUNTER_IN_PROGRESS
            && let Some(remaining) = self.defense_ms
        {
            if remaining <= diff {
                self.spawn_defenders();
                self.defense_ms = Some(RAZORGORE_DEFENSE_MS);
            } else {
                self.defense_ms = Some(remaining - diff);
            }
        }
        // The 30 s wipe-reset: respawn Razorgore and the dragon eggs. upstream: the `m_uiResetTimer`.
        if let Some(remaining) = self.razorgore_reset_ms {
            if remaining <= diff {
                self.razorgore_reset_ms = None;
                if let Some(razorgore) = self.razorgore {
                    self.pending.push(MapEffect::RespawnCreature(razorgore));
                }
                // A bare `pEgg->Respawn()` upstream: the eggs are spawned by default, so only
                // their pending respawn is pulled forward and no despawn window is ever read.
                self.pending.push(MapEffect::RespawnGameObject {
                    entry: GO_BLACK_DRAGON_EGG,
                    despawn_secs: DO_RESPAWN_GAMEOBJECT_DEFAULT_SECS,
                });
            } else {
                self.razorgore_reset_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.nefarian_spawn_ms {
            if remaining <= diff {
                self.nefarian_spawn_ms = None;
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry: NPC_NEFARIAN,
                    position: NEFARIAN_SPAWN,
                    despawn_ms: 0,
                });
                // Dismiss Lord Victor Nefarius as his true form descends — unless the event
                // already unwound (a FAIL during the 5 s beat) or he is already gone. upstream:
                // the `!nefarius->IsDespawned() && GetData(TYPE_NEFARIAN) == SPECIAL` guard on the
                // `SPELL_SHADOWBLINK_OUTRO` + forced despawn.
                if self.slot(TYPE_NEFARIAN) == ENCOUNTER_SPECIAL
                    && !self.nefarius_dismissed
                    && let Some(nefarius) = self.nefarius
                {
                    self.pending.push(MapEffect::NotifyCreature {
                        target: nefarius,
                        sender: ObjectGuid::EMPTY,
                        event: EVENT_NEFARIUS_OUTRO,
                    });
                    self.nefarius_dismissed = true;
                }
            } else {
                self.nefarian_spawn_ms = Some(remaining - diff);
            }
        }
        // Each Suppression Device fumes its slow-aura trap on its own 5 s clock (seeded
        // staggered), pulsing only while armed; a disarmed device stays dark until its rearm
        // countdown runs out, and Broodlord's death by itself stops nothing — an un-disarmed
        // device keeps fuming until the next reload sweeps it. upstream:
        // `go_ai_suppression::UpdateAI` — the trap-spell cast gated on `GO_READY` (the
        // `SendGameObjectCustomAnim` beat has no MapEffect; the cast alone is driven). Each
        // device casts its own area aura, so a gameobject is the spell caster (see
        // `world::spell_area_targets`'s GO-caster arm).
        let mut pulses = Vec::new();
        for device in &mut self.suppression_devices {
            if device.rearm_ms > 0 {
                device.rearm_ms = device.rearm_ms.saturating_sub(diff);
            }
            if device.fume_ms <= diff {
                device.fume_ms = SUPPRESSION_PULSE_MS;
                if device.rearm_ms == 0 {
                    pulses.push(device.guid);
                }
            } else {
                device.fume_ms -= diff;
            }
        }
        for guid in pulses {
            self.pending.push(MapEffect::GameObjectCastSpell {
                object: guid,
                target: guid,
                spell: SPELL_SUPPRESSION_AURA,
            });
        }
    }

    fn on_loot_state_change(&mut self, entry: u32, guid: ObjectGuid, state: u8, _user: ObjectGuid) {
        // A disarmed Suppression Device (the engine reports the trap's `GO_ACTIVATED`, no user)
        // goes dark: while Broodlord lives it rearms 30 s–2 min later; once he is dead it never
        // rearms again within the instance lifetime. upstream:
        // `go_ai_suppression::OnLootStateChange`.
        if entry != GO_SUPPRESSION_DEVICE || state != go_loot_state::ACTIVATED {
            return;
        }
        let rearm_ms = if self.slot(TYPE_LASHLAYER) == ENCOUNTER_DONE {
            SUPPRESSION_DEAD_REARM_MS
        } else {
            urand(SUPPRESSION_REARM_MIN_MS, SUPPRESSION_REARM_MAX_MS)
        };
        if let Some(device) = self
            .suppression_devices
            .iter_mut()
            .find(|device| device.guid == guid)
        {
            device.rearm_ms = rearm_ms;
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

#[cfg(test)]
mod tests {
    use super::{
        AREATRIGGER_VAEL_INTRO, DATA_EGG_DESTROYED, DATA_ORB_READY, DRAKONID_ENTRIES,
        DRAKONID_SPAWNERS, EVENT_RAZORGORE_RELEASE, EVENT_VAEL_BEGIN_INTRO, FACTION_BLACK_DRAGON,
        GO_BLACK_DRAGON_EGG, GO_DOOR_RAZORGORE_ENTER, GO_DOOR_VAELASTRASZ, GO_DRAKONID_BONES,
        GO_FLAG_NO_INTERACT, GO_ORB_OF_DOMINATION, GO_SUPPRESSION_DEVICE, InstanceBlackwingLair,
        MAX_DRAKONID_SUMMONS, NPC_BLACKWING_LEGIONNAIRE, NPC_BONE_CONSTRUCT, NPC_DRAGONSPAWN,
        NPC_GRETHOK_CONTROLLER, NPC_LORD_VICTOR_NEFARIUS, NPC_MONSTER_GENERATOR, NPC_NEFARIAN,
        NPC_RAZORGORE, NPC_VAELASTRASZ, NefarianAi, RAZORGORE_DEFENSE_FIRST_MS, RAZORGORE_RESET_MS,
        SCEPTER_START_MS, SCEPTER_THIRTY_MIN_MS, SCEPTER_TWO_HOURS_MS, SPELL_NEFARIUS_BARRIER,
        SPELL_SPEED_BURST, SPELL_SUPPRESSION_AURA, SUPPRESSION_PULSE_MS, SUPPRESSION_REARM_MAX_MS,
        SUPPRESSION_REARM_MIN_MS, TYPE_CHROMA_LBREATH, TYPE_CHROMA_RBREATH, TYPE_EBONROC,
        TYPE_FIREMAW, TYPE_FLAMEGOR, TYPE_LASHLAYER, TYPE_NEFA_LTUNNEL, TYPE_NEFA_RTUNNEL,
        TYPE_NEFARIAN, TYPE_QUEST_SCEPTER, TYPE_RAZORGORE, TYPE_VAELASTRASZ,
        UNIT_FLAG_UNINTERACTIBLE, UNIT_NPC_FLAG_GOSSIP, VictorNefariusAi, YELL_REDSHARD_TAUNT_1,
        chromatic_selection, class_call_matches, gossip_action, roll_distinct_pair,
    };
    use super::{
        OrbOfDomination, PossessRazorgore, RAZORGORE_POSSESS_BAR, RazorgoreAi, SPELL_DRAGON_ORB,
        SPELL_MIND_EXHAUSTION, SPELL_POSSESS, SPELL_POSSESS_VISUAL,
    };
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::GoUseScript;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
        ENCOUNTER_SPECIAL, MapEffect, MapScript, decode_instance_data, encode_instance_data,
        go_loot_state,
    };
    use world_core::world::testkit::ScriptHarness;

    fn at(x: f32) -> Position {
        Position {
            map: 469,
            zone: 0,
            x,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// Lord Victor Nefarius' template (10162) has `npcflags = 0`; it is his `Reset` that opens the
    /// gossip the raid starts the encounter from, and makes him interactible. Without it no gossip
    /// window opens and Nefarian can never be attempted.
    /// upstream: `boss_victor_nefarius.cpp` `Reset` (`SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`,
    /// `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNINTERACTIBLE)`).
    #[tokio::test]
    async fn victor_nefarius_resets_with_his_gossip_open() {
        // Arrange / Act — the world spawn in Blackwing Lair.
        let mut map = ScriptHarness::new().with_map_id(469, 1);
        let nefarius = map.spawn_scripted(
            NPC_LORD_VICTOR_NEFARIUS,
            Box::<VictorNefariusAi>::default(),
            |creature| {
                creature.npc_flags = 0;
                creature.unit_flags |= UNIT_FLAG_UNINTERACTIBLE;
            },
        );

        // Assert
        let creature = map.creature(nefarius).expect("Nefarius is on the map");
        assert_ne!(creature.npc_flags & UNIT_NPC_FLAG_GOSSIP, 0, "gossip open");
        assert_eq!(
            creature.unit_flags & UNIT_FLAG_UNINTERACTIBLE,
            0,
            "interactible"
        );
    }

    /// The same entry stands in the Blackrock Spire stadium, where upstream's `Reset` bails before
    /// touching anything: no gossip there.
    /// upstream: `boss_victor_nefarius.cpp` `Reset`'s `if (GetMapId() != MAP_ID_BWL) return;`.
    #[tokio::test]
    async fn the_stadium_nefarius_offers_no_gossip() {
        // Arrange / Act — the Blackrock Spire copy of the same entry.
        let mut map = ScriptHarness::new().with_map_id(229, 1);
        let nefarius = map.spawn_scripted(
            NPC_LORD_VICTOR_NEFARIUS,
            Box::<VictorNefariusAi>::default(),
            |creature| creature.npc_flags = 0,
        );

        // Assert
        let creature = map.creature(nefarius).expect("Nefarius is on the map");
        assert_eq!(creature.npc_flags & UNIT_NPC_FLAG_GOSSIP, 0);
    }

    /// The Bone Constructs his 20% Raise Undead Drakonid call brings up leave their bodies only five
    /// seconds; any other summon keeps its template decay. upstream: `boss_nefarian.cpp`
    /// `JustSummoned` (`if (summoned->GetEntry() == NPC_BONE_CONSTRUCT) SetCorpseDelay(5)`).
    #[tokio::test]
    async fn nefarians_bone_constructs_decay_in_five_seconds() {
        // Arrange — Nefarian with a Bone Construct and an unrelated summon.
        let mut map = ScriptHarness::new().with_map_id(469, 1);
        let nefarian = map.spawn_scripted(NPC_NEFARIAN, Box::<NefarianAi>::default(), |_| {});
        let construct = map.spawn_creature(NPC_BONE_CONSTRUCT, |_| {});
        let other = map.spawn_creature(NPC_DRAGONSPAWN, |_| {});

        // Act
        map.dispatch(nefarian, |script, ctx| {
            script.on_summoned(ctx, construct, NPC_BONE_CONSTRUCT);
            script.on_summoned(ctx, other, NPC_DRAGONSPAWN);
        });

        // Assert
        assert_eq!(map.corpse_delay_override(construct), Some(5));
        assert_eq!(map.corpse_delay_override(other), None);
    }

    /// Nefarian's template (11583) carries `UNIT_FLAG_UNINTERACTIBLE`; upstream's attack start, once
    /// he lands, removes it. Kept, he cannot be targeted or meleed and the encounter cannot end.
    /// upstream: `boss_nefarian.cpp` `HandleAttackStart` (`RemoveFlag(UNIT_FIELD_FLAGS,
    /// UNIT_FLAG_UNINTERACTIBLE)`).
    #[tokio::test]
    async fn nefarian_is_attackable_once_he_engages() {
        // Arrange — Nefarian is summoned with his template flags (0x02000040).
        let mut map = ScriptHarness::new().with_map_id(469, 1);
        let nefarian = map.spawn_scripted(NPC_NEFARIAN, Box::<NefarianAi>::default(), |creature| {
            creature.unit_flags = 0x0200_0040;
        });

        // Act — he lands and engages.
        land_nefarian(&mut map, nefarian);

        // Assert
        let creature = map.creature(nefarian).expect("Nefarian is on the map");
        assert_eq!(creature.unit_flags & UNIT_FLAG_UNINTERACTIBLE, 0);
    }

    /// The orb hands Razorgore over through its own spell, not a scripted possession: locked until
    /// Grethok falls, then the GOOBER casts Dragon Orb (19869) on its user, whose Possess (19832)
    /// carries the 90 s limit and the Mind Exhaustion lockout.
    /// upstream: `gameobject_template` 177808 (`data10 = 19869`) behind `GO_FLAG_NO_INTERACT`.
    #[tokio::test]
    async fn the_orb_of_domination_hands_razorgore_over_through_dragon_orb() {
        // Arrange — the raid stands at the orb before and after Grethok's death.
        let mut locked = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_map_script(Box::<InstanceBlackwingLair>::default());
        let mut open_bwl = InstanceBlackwingLair::default();
        open_bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);
        let _ = open_bwl.take_effects();
        let mut open = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_map_script(Box::new(open_bwl));
        let use_orb = |map: &mut ScriptHarness| {
            let player = map.spawn_player();
            let razorgore =
                map.spawn_scripted(NPC_RAZORGORE, Box::<RazorgoreAi>::default(), |_| {});
            let consumed = OrbOfDomination.on_use(&mut map.event_ctx(player, ObjectGuid::EMPTY));
            (consumed, map.charmer_of(razorgore))
        };

        // Act / Assert — locked: the use goes nowhere.
        assert_eq!(use_orb(&mut locked), (true, None));
        // Act / Assert — open: the goober spell does the work, nothing is seized by hand.
        assert_eq!(use_orb(&mut open), (false, None));
    }

    /// Possess (19832) on Razorgore: its caster is exhausted and Razorgore shrinks as it lands, the
    /// possessor drives his Calm Dragonkin / Destroy Egg bar, and when it ends he is released and
    /// drops the shrink and the possess visual.
    /// upstream: `boss_razorgore.cpp` `PossessRazorgore::OnApply` and his `CharmedSpellList`
    /// (`InitPossessCreateSpells`).
    #[tokio::test]
    async fn possess_razorgore_exhausts_its_caster_and_shrinks_him_while_it_lasts() {
        use world_core::spells::SpellTemplate;
        let self_marker = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [22, 0, 0];
            spell.misc_value = [1, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell
        };
        // Arrange — 19832: apply aura MOD_POSSESS (2) on Razorgore.
        let mut possess = SpellTemplate::test_zeroed();
        possess.id = SPELL_POSSESS;
        possess.effect = [6, 0, 0];
        possess.implicit_target_a = [6, 0, 0];
        possess.apply_aura = [2, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([
                possess,
                self_marker(SPELL_MIND_EXHAUSTION),
                self_marker(SPELL_DRAGON_ORB),
                self_marker(SPELL_POSSESS_VISUAL),
            ])
            .with_aura_scripts([(
                SPELL_POSSESS,
                Box::new(PossessRazorgore) as Box<dyn world_core::scripts::AuraScript>,
            )]);
        let player = map.spawn_player();
        let razorgore = map.spawn_scripted(NPC_RAZORGORE, Box::<RazorgoreAi>::default(), |_| {});
        map.apply_aura(razorgore, razorgore, SPELL_POSSESS_VISUAL);

        // Act — the possess lands.
        map.apply_aura(player, razorgore, SPELL_POSSESS);

        // Assert
        assert_eq!(map.charmer_of(razorgore), Some(player));
        assert_eq!(
            map.controlled_spells(razorgore),
            RAZORGORE_POSSESS_BAR.to_vec()
        );
        assert_eq!(
            map.aura_casters(player, SPELL_MIND_EXHAUSTION),
            vec![player]
        );
        assert_eq!(
            map.aura_casters(razorgore, SPELL_DRAGON_ORB),
            vec![razorgore]
        );

        // Act — it runs out.
        map.remove_aura(razorgore, SPELL_POSSESS);

        // Assert
        assert_eq!(map.charmer_of(razorgore), None);
        assert!(map.aura_casters(razorgore, SPELL_DRAGON_ORB).is_empty());
        assert!(map.aura_casters(razorgore, SPELL_POSSESS_VISUAL).is_empty());
    }

    /// Possess Razorgore's two casts name different things: the possessor's Mind Exhaustion names
    /// the possessor (an exclude-caster stand-in is refused), while Razorgore's Dragon Orb names no
    /// unit (a unit-target stand-in has nothing to land on).
    /// upstream: `boss_razorgore.cpp` `PossessRazorgore::OnApply` — `caster->CastSpell(caster,
    /// SPELL_MIND_EXHAUSTION, …)` and `aura->GetTarget()->CastSpell(nullptr, SPELL_DRAGON_ORB, …)`
    /// → classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4902-4908, :5076-5079).
    #[tokio::test]
    async fn possess_razorgore_names_its_caster_and_leaves_the_orb_unaimed() {
        use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT};
        let marker = |id: u32, target: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [target, 0, 0];
            spell.apply_aura = [22, 0, 0];
            spell.misc_value = [1, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell
        };
        // Arrange
        let mut possess = SpellTemplate::test_zeroed();
        possess.id = SPELL_POSSESS;
        possess.effect = [6, 0, 0];
        possess.implicit_target_a = [6, 0, 0];
        possess.apply_aura = [2, 0, 0];
        let mut exhaustion = marker(SPELL_MIND_EXHAUSTION, 1);
        exhaustion.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([possess, exhaustion, marker(SPELL_DRAGON_ORB, TARGET_UNIT)])
            .with_aura_scripts([(
                SPELL_POSSESS,
                Box::new(PossessRazorgore) as Box<dyn world_core::scripts::AuraScript>,
            )]);
        let player = map.spawn_player();
        let razorgore = map.spawn_scripted(NPC_RAZORGORE, Box::<RazorgoreAi>::default(), |_| {});

        // Act
        map.apply_aura(player, razorgore, SPELL_POSSESS);

        // Assert
        assert!(
            map.aura_casters(player, SPELL_MIND_EXHAUSTION).is_empty(),
            "CastSpell(caster) of an exclude-caster spell is refused"
        );
        assert!(
            map.aura_casters(razorgore, SPELL_DRAGON_ORB).is_empty(),
            "CastSpell(nullptr) names no unit for a unit-target spell"
        );
    }

    /// Every unit Explode Orb strikes sets off its Explosion (20038), an exclude-caster spell: cast
    /// naming the struck unit, as upstream does, `CheckCast` would refuse it and nothing would
    /// explode; cast at no unit it goes off. `UPSTREAM_BUGS.md` (Explode Orb's struck units cast
    /// their exclude-caster Explosion at themselves).
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` case 20037 —
    /// `unitTarget->CastSpell(unitTarget, 20038, TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn explode_orb_sets_off_each_struck_units_explosion() {
        use super::{ExplodeOrb, SPELL_EXPLODE_ORB_EFFECT};
        use world_core::scripts::SpellScript;
        use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate};
        // Arrange
        let mut explosion = SpellTemplate::test_zeroed();
        explosion.id = SPELL_EXPLODE_ORB_EFFECT;
        explosion.effect = [6, 0, 0];
        explosion.implicit_target_a = [1, 0, 0];
        explosion.apply_aura = [22, 0, 0];
        explosion.misc_value = [1, 0, 0];
        explosion.base_dice = [1, 0, 0];
        explosion.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([explosion]);
        let struck = map.spawn_player();
        let orb = map.spawn_creature(14_449, |_| {});

        // Act
        ExplodeOrb.on_effect(&mut map.ctx(struck), orb);

        // Assert
        assert_eq!(
            map.aura_casters(struck, SPELL_EXPLODE_ORB_EFFECT),
            vec![struck],
            "the struck unit's explosion goes off"
        );
    }

    /// The possess visual (23014, which also raises the damage he takes) comes off Razorgore when
    /// he enters combat and again when the eggs are gone and he is released.
    /// upstream: `boss_razorgore.cpp` `boss_razorgoreAI::Aggro` and `ReceiveAIEvent`
    /// (`AI_EVENT_CUSTOM_A`), each `RemoveAurasDueToSpell(SPELL_POSSESS_VISUAL)`.
    #[tokio::test]
    async fn razorgore_drops_the_possess_visual_on_aggro_and_on_release() {
        use world_core::spells::SpellTemplate;
        // Arrange
        let mut visual = SpellTemplate::test_zeroed();
        visual.id = SPELL_POSSESS_VISUAL;
        visual.effect = [6, 0, 0];
        visual.implicit_target_a = [1, 0, 0];
        visual.apply_aura = [22, 0, 0];
        visual.misc_value = [1, 0, 0];
        visual.base_dice = [1, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([visual]);
        let player = map.spawn_player();
        let razorgore = map.spawn_scripted(NPC_RAZORGORE, Box::<RazorgoreAi>::default(), |_| {});
        map.apply_aura(razorgore, razorgore, SPELL_POSSESS_VISUAL);

        // Act — he is pulled.
        map.engage(razorgore, player);

        // Assert
        assert!(map.aura_casters(razorgore, SPELL_POSSESS_VISUAL).is_empty());

        // Arrange — the visual is back (another possession), then the last egg breaks.
        map.apply_aura(razorgore, razorgore, SPELL_POSSESS_VISUAL);

        // Act
        map.dispatch(razorgore, |script, ctx| {
            script.on_notify(ctx, ObjectGuid::EMPTY, EVENT_RAZORGORE_RELEASE);
        });

        // Assert
        assert!(map.aura_casters(razorgore, SPELL_POSSESS_VISUAL).is_empty());
    }

    /// Speed Burst (25184, +100% run speed, permanent) carries Nefarian's fly-in only: his attack
    /// start strips it, so he fights the raid at his normal run speed. Kept, he chases every feared
    /// or repositioning raider at double speed for the whole encounter.
    /// upstream: `boss_nefarian.cpp` `JustRespawned` (`DoCastSpellIfCan(SPELL_SPEED_BURST)`) and
    /// `HandleAttackStart` (`RemoveAurasDueToSpell(SPELL_SPEED_BURST)`).
    #[tokio::test]
    async fn nefarian_sheds_speed_burst_when_he_engages() {
        // Arrange — 25184: apply aura (6) MOD_INCREASE_SPEED (31) on himself (TARGET_UNIT_CASTER).
        let mut speed_burst = world_core::spells::SpellTemplate::test_zeroed();
        speed_burst.id = SPELL_SPEED_BURST;
        speed_burst.effect = [6, 0, 0];
        speed_burst.implicit_target_a = [1, 0, 0];
        speed_burst.apply_aura = [31, 0, 0];
        speed_burst.base_points = [99, 0, 0];
        speed_burst.base_dice = [1, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([speed_burst]);

        let nefarian = map.spawn_scripted(NPC_NEFARIAN, Box::<NefarianAi>::default(), |_| {});
        assert_eq!(
            map.aura_casters(nefarian, SPELL_SPEED_BURST),
            vec![nefarian],
            "he flies in under Speed Burst"
        );

        // Act — Nefarian lands and engages.
        land_nefarian(&mut map, nefarian);

        // Assert
        assert!(
            map.aura_casters(nefarian, SPELL_SPEED_BURST).is_empty(),
            "Speed Burst is gone once he fights"
        );
    }

    /// Drives Nefarian through the end of his fly-in: the landing node, then the 4 s beat before
    /// his attack start. upstream: `boss_nefarian.cpp` `MovementInform` case 9 →
    /// `ResetTimer(NEFARIAN_ATTACK_START, 4000)`.
    fn land_nefarian(map: &mut ScriptHarness, nefarian: ObjectGuid) {
        map.dispatch(nefarian, |script, ctx| {
            script.on_movement_inform(ctx, world_core::scripts::WAYPOINT_MOTION_TYPE, 9);
        });
        map.update(nefarian, 4_000);
    }

    /// Nefarian descends along his `creature_movement_template` path 0 from his sky spawn and only
    /// joins the fight 4 s after touching down at its ninth node — no zone combat, no swinging and
    /// no attackability while he is still in the air. upstream: `boss_nefarian.cpp` `JustRespawned`
    /// → `StartLanding` (`MoveWaypoint(0)`), `MovementInform` (case 9: land, `MoveIdle`, 4 s timer)
    /// and `HandleAttackStart` (`SetInCombatWithZone`, `RemoveFlag(UNIT_FLAG_UNINTERACTIBLE)`).
    #[tokio::test]
    async fn nefarian_flies_in_along_his_path_before_he_fights() {
        use world_core::motion::motion_master::GeneratorKind;
        // Arrange — his nine-node descent; a raider already in the room.
        let mut map = ScriptHarness::new().with_map_id(469, 1);
        map.add_movement_path(
            NPC_NEFARIAN,
            0,
            &[
                (1, -7_348.8, -1_495.1, 552.5),
                (2, -7_386.0, -1_440.0, 540.0),
                (3, -7_420.0, -1_400.0, 525.0),
                (4, -7_450.0, -1_360.0, 510.0),
                (5, -7_470.0, -1_330.0, 500.0),
                (6, -7_485.0, -1_300.0, 490.0),
                (7, -7_495.0, -1_280.0, 483.0),
                (8, -7_500.0, -1_265.0, 479.0),
                (9, -7_502.0, -1_256.5, 476.8),
            ],
        );
        let player = map.spawn_player_at(-7_510.0, -1_250.0, 476.8);

        // Act — he spawns in the sky.
        let nefarian = map.spawn_scripted(NPC_NEFARIAN, Box::<NefarianAi>::default(), |creature| {
            creature.unit_flags = 0x0200_0040;
            creature.faction = 103;
            creature.position.x = -7_348.8;
            creature.position.y = -1_495.1;
            creature.position.z = 552.5;
        });

        // Assert — flying the path, not fighting.
        assert_eq!(map.motion_kind(nefarian), Some(GeneratorKind::Waypoint));
        assert!(!map.in_combat(nefarian), "no zone combat from the sky");
        let flags = map.creature(nefarian).map_or(0, |c| c.unit_flags);
        assert_ne!(
            flags & UNIT_FLAG_UNINTERACTIBLE,
            0,
            "unattackable in flight"
        );

        // Act — he touches down; the 4 s beat runs.
        map.dispatch(nefarian, |script, ctx| {
            script.on_movement_inform(ctx, world_core::scripts::WAYPOINT_MOTION_TYPE, 9);
        });
        map.update(nefarian, 3_900);

        // Assert — parked on the floor, still waiting.
        assert_ne!(map.motion_kind(nefarian), Some(GeneratorKind::Waypoint));
        assert!(!map.in_combat(nefarian), "not yet");

        // Act / Assert — the beat ends: he fights, and can be fought.
        map.update(nefarian, 100);
        assert!(map.in_combat(nefarian), "SetInCombatWithZone");
        let flags = map.creature(nefarian).map_or(0, |c| c.unit_flags);
        assert_eq!(flags & UNIT_FLAG_UNINTERACTIBLE, 0);
        let _ = player;
    }

    /// Phase 1 turns Nefarius hostile with a TEMPORARY faction that a wipe restores when he gets
    /// home, and his Reset re-opens his gossip and drops the barrier — so the raid can start the
    /// event again. A permanent faction swap left him hostile and immune for the rest of the
    /// lockout.
    /// upstream: `boss_victor_nefarius.cpp` `JustDidDialogueStep` (`SetFactionTemporary(
    /// FACTION_BLACK_DRAGON, TEMPFACTION_RESTORE_REACH_HOME | TEMPFACTION_RESTORE_RESPAWN)`),
    /// `Reset`, `JustReachedHome` → `SetData(TYPE_NEFARIAN, FAIL)`.
    #[tokio::test]
    async fn a_phase_one_wipe_gives_nefarius_back_his_faction_and_gossip() {
        // Arrange — 22663 as the all-school immunity aura (39, mask 127) on himself; the raid talks
        // him into phase 1.
        let mut barrier = world_core::spells::SpellTemplate::test_zeroed();
        barrier.id = SPELL_NEFARIUS_BARRIER;
        barrier.effect = [6, 0, 0];
        barrier.implicit_target_a = [1, 0, 0];
        barrier.apply_aura = [39, 0, 0];
        barrier.misc_value = [127, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_map_script(Box::<InstanceBlackwingLair>::default())
            .with_spells([barrier]);
        let player = map.spawn_player();
        let nefarius = map.spawn_scripted(
            NPC_LORD_VICTOR_NEFARIUS,
            Box::<VictorNefariusAi>::default(),
            |creature| creature.faction = 35,
        );
        map.dispatch(nefarius, |script, ctx| {
            script.on_gossip_select(ctx, player, 0, gossip_action::INFO_DEF + 3);
        });
        map.update(nefarius, 4_000);
        map.update(nefarius, 5_000);
        assert_eq!(
            map.creature(nefarius).map(|c| c.faction),
            Some(FACTION_BLACK_DRAGON),
            "phase 1 is hostile"
        );
        assert_eq!(
            map.aura_casters(nefarius, SPELL_NEFARIUS_BARRIER),
            vec![nefarius],
            "phase 1 is barriered"
        );

        // Act — the raid wipes and he goes home.
        map.evade(nefarius);
        map.reach_home(nefarius);

        // Assert
        let creature = map.creature(nefarius).expect("Nefarius is on the map");
        assert_eq!(creature.faction, 35, "faction restored");
        assert_ne!(
            creature.npc_flags & UNIT_NPC_FLAG_GOSSIP,
            0,
            "gossip re-opened"
        );
        assert!(
            map.aura_casters(nefarius, SPELL_NEFARIUS_BARRIER)
                .is_empty(),
            "barrier gone"
        );
        assert_eq!(map.map_data(TYPE_NEFARIAN), ENCOUNTER_FAIL);
    }

    /// Phase 1 opens with Nefarius raising his barrier and shadow-blinking away, unselectable; he
    /// blinks again 40 s in and every 30-40 s after, so his bolts and fears come from shifting
    /// spots around the room. upstream: `boss_victor_nefarius.cpp` `JustDidDialogueStep`
    /// (`SPELL_NEFARIUS_BARRIER` 22663, `SPELL_SHADOWBLINK` 22664, `SetFlag(UNIT_FLAG_UNINTERACTIBLE)`)
    /// and the `NEFARIUS_SHADOW_BLINK` action (40 s, then `urand(30, 40)` s).
    #[tokio::test]
    async fn nefarius_shadowblinks_through_phase_one() {
        use world_core::spells::SpellTemplate;
        // A self-applied marker aura for each spell, so a landed cast shows on him.
        let marker = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [22, 0, 0];
            spell.misc_value = [1, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell
        };
        // Arrange — the raid talks him into phase 1.
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_map_script(Box::<InstanceBlackwingLair>::default())
            .with_spells([marker(22_663), marker(22_664)]);
        let player = map.spawn_player();
        let nefarius = map.spawn_scripted(
            NPC_LORD_VICTOR_NEFARIUS,
            Box::<VictorNefariusAi>::default(),
            |creature| creature.faction = 35,
        );
        map.dispatch(nefarius, |script, ctx| {
            script.on_gossip_select(ctx, player, 0, gossip_action::INFO_DEF + 3);
        });
        map.update(nefarius, 4_000);

        // Act — the speech ends: phase 1.
        map.update(nefarius, 5_000);

        // Assert
        assert_eq!(
            map.aura_casters(nefarius, 22_663),
            vec![nefarius],
            "barrier"
        );
        assert_eq!(
            map.aura_casters(nefarius, 22_664),
            vec![nefarius],
            "first blink"
        );
        let flags = map.creature(nefarius).map_or(0, |c| c.unit_flags);
        assert_ne!(flags & UNIT_FLAG_UNINTERACTIBLE, 0, "unselectable");

        // Act / Assert — the next blink waits 40 s.
        map.remove_aura(nefarius, 22_664);
        for _ in 0..79 {
            map.update(nefarius, 500);
        }
        assert!(map.aura_casters(nefarius, 22_664).is_empty(), "39.5 s in");
        map.update(nefarius, 500);
        assert_eq!(
            map.aura_casters(nefarius, 22_664),
            vec![nefarius],
            "40 s in"
        );
    }

    #[test]
    fn clearing_a_wing_shuts_the_gate_then_opens_its_exit_door() {
        // Arrange
        let mut bwl = InstanceBlackwingLair::default();

        // Act — Vaelastrasz engages, then dies.
        bwl.set_data(TYPE_VAELASTRASZ, ENCOUNTER_IN_PROGRESS);
        let on_engage = bwl.take_effects();
        bwl.set_data(TYPE_VAELASTRASZ, ENCOUNTER_DONE);
        let on_death = bwl.take_effects();

        // Assert — the main gate shut on the pull; on the kill it reopens (nothing else running)
        // and Vael's door opens, sealing the way back.
        assert!(on_engage.contains(&MapEffect::UseDoorOrButton(GO_DOOR_RAZORGORE_ENTER)));
        assert!(on_death.contains(&MapEffect::UseDoorOrButton(GO_DOOR_RAZORGORE_ENTER)));
        assert!(on_death.contains(&MapEffect::UseDoorOrButton(GO_DOOR_VAELASTRASZ)));
    }

    #[test]
    fn every_nefarian_class_call_accepts_only_its_matching_class() {
        // Arrange — the nine vanilla classes and their class-call spells.
        let calls = [
            (1, 23_397),
            (2, 23_418),
            (3, 23_436),
            (4, 23_414),
            (5, 23_401),
            (7, 23_425),
            (8, 23_410),
            (9, 23_427),
            (11, 23_398),
        ];

        // Act / Assert — each spell keeps its own class and rejects every other class.
        for &(required, spell) in &calls {
            for &(target, _) in &calls {
                assert_eq!(
                    class_call_matches(required, target),
                    required == target,
                    "class call {spell} filtering class {target}",
                );
            }
        }
    }

    #[test]
    fn bwl_boss_fail_states_are_stored_for_every_new_evade_hook() {
        // Arrange / Act / Assert — all four encounter slots touched by the new evade hooks retain FAIL.
        for slot in [TYPE_FIREMAW, TYPE_EBONROC, TYPE_FLAMEGOR, TYPE_LASHLAYER] {
            let mut bwl = InstanceBlackwingLair::default();
            bwl.set_data(slot, ENCOUNTER_IN_PROGRESS);
            let _ = bwl.take_effects();
            bwl.set_data(slot, ENCOUNTER_FAIL);
            assert_eq!(bwl.get_data(slot), ENCOUNTER_FAIL, "encounter slot {slot}");
        }
    }

    #[test]
    fn razorgore_fail_relocks_the_orb_and_schedules_the_encounter_reset() {
        // Arrange — Razorgore is present and the egg-room encounter is active.
        let mut bwl = InstanceBlackwingLair::default();
        let razorgore = ObjectGuid::from_raw(42);
        bwl.on_creature_create(NPC_RAZORGORE, razorgore, at(0.0));
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act — the encounter fails.
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_FAIL);
        let effects = bwl.take_effects();

        // Assert — the orb is locked immediately, then Razorgore is restored on the 30 s reset.
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_ORB_OF_DOMINATION,
            flag: GO_FLAG_NO_INTERACT,
            on: true,
        }));
        bwl.update(RAZORGORE_RESET_MS);
        assert!(
            bwl.take_effects()
                .contains(&MapEffect::RespawnCreature(razorgore))
        );
    }

    /// The trap-aura pulses drained from `bwl`, by casting device guid.
    fn drained_pulses(bwl: &mut InstanceBlackwingLair) -> Vec<ObjectGuid> {
        bwl.take_effects()
            .iter()
            .filter_map(|e| match e {
                MapEffect::GameObjectCastSpell { object, spell, .. }
                    if *spell == SPELL_SUPPRESSION_AURA =>
                {
                    Some(*object)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_disarmed_suppression_device_goes_dark_while_its_neighbours_keep_fuming() {
        // Arrange — two devices stand in the corridor, each fume clock seeded within 5 s.
        let mut bwl = InstanceBlackwingLair::default();
        let (disarmed, armed) = (ObjectGuid::from_raw(900), ObjectGuid::from_raw(901));
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, disarmed);
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, armed);
        bwl.update(SUPPRESSION_PULSE_MS);
        let opening = drained_pulses(&mut bwl);
        assert!(
            opening.contains(&disarmed) && opening.contains(&armed),
            "both armed devices pulse within one 5 s window"
        );

        // Act — a rogue disarms the first device (GO_ACTIVATED, no user).
        bwl.on_loot_state_change(
            GO_SUPPRESSION_DEVICE,
            disarmed,
            go_loot_state::ACTIVATED,
            ObjectGuid::EMPTY,
        );
        bwl.update(SUPPRESSION_REARM_MIN_MS - SUPPRESSION_PULSE_MS);

        // Assert — inside the sub-30 s window only the untouched device fumes.
        let pulses = drained_pulses(&mut bwl);
        assert!(!pulses.contains(&disarmed), "the disarmed device is dark");
        assert!(pulses.contains(&armed), "its neighbour keeps fuming");
    }

    #[test]
    fn a_disarmed_device_rearms_within_two_minutes_while_broodlord_lives() {
        // Arrange — one device, disarmed.
        let mut bwl = InstanceBlackwingLair::default();
        let device = ObjectGuid::from_raw(900);
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, device);
        bwl.on_loot_state_change(
            GO_SUPPRESSION_DEVICE,
            device,
            go_loot_state::ACTIVATED,
            ObjectGuid::EMPTY,
        );

        // Act — run out the full 30 s–2 min rearm window, then one more pulse beat.
        bwl.update(SUPPRESSION_REARM_MAX_MS);
        bwl.update(SUPPRESSION_PULSE_MS);

        // Assert — the device rearmed on its randomized clock and fumes again.
        assert!(drained_pulses(&mut bwl).contains(&device));
    }

    #[test]
    fn a_device_disarmed_after_broodlords_death_never_rearms() {
        // Arrange — the device outlives Broodlord and, un-disarmed, keeps fuming (upstream only
        // a reload sweeps it).
        let mut bwl = InstanceBlackwingLair::default();
        let device = ObjectGuid::from_raw(900);
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, device);
        bwl.set_data(TYPE_LASHLAYER, ENCOUNTER_DONE);
        let _ = bwl.take_effects();
        bwl.update(SUPPRESSION_PULSE_MS);
        assert!(
            drained_pulses(&mut bwl).contains(&device),
            "Broodlord's death alone stops nothing"
        );

        // Act — disarm it now, then wait far past the while-alive rearm window.
        bwl.on_loot_state_change(
            GO_SUPPRESSION_DEVICE,
            device,
            go_loot_state::ACTIVATED,
            ObjectGuid::EMPTY,
        );
        bwl.update(SUPPRESSION_REARM_MAX_MS * 10);

        // Assert — it stays dark for the instance lifetime (upstream's 7-day park).
        assert!(drained_pulses(&mut bwl).is_empty());
    }

    #[test]
    fn suppression_devices_are_swept_at_load_once_broodlord_is_done() {
        // Arrange — a reload with TYPE_LASHLAYER already DONE.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.restore_state(&[0, 0, ENCOUNTER_DONE]);

        // Act — the devices arrive as the map's objects load.
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, ObjectGuid::from_raw(900));
        bwl.on_object_create(GO_SUPPRESSION_DEVICE, ObjectGuid::from_raw(901));
        let on_load = bwl.take_effects();
        bwl.update(SUPPRESSION_PULSE_MS);

        // Assert — one entry-wide sweep despawns them, and none is tracked to pulse.
        assert_eq!(
            on_load.as_slice(),
            [MapEffect::DespawnGameObject {
                entry: GO_SUPPRESSION_DEVICE
            }]
        );
        assert!(drained_pulses(&mut bwl).is_empty());
    }

    #[test]
    fn felling_the_drakonid_quota_descends_nefarian() {
        // Arrange — the Nefarian event is underway.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act — slay the full drakonid quota, then let the 5 s descent beat elapse.
        for _ in 0..MAX_DRAKONID_SUMMONS {
            bwl.on_creature_death(DRAKONID_ENTRIES[0], ObjectGuid::EMPTY);
        }
        assert_eq!(bwl.get_data(TYPE_NEFARIAN), ENCOUNTER_SPECIAL);
        let _ = bwl.take_effects();
        bwl.update(5_000);

        // Assert — the descent beat elapses and Nefarian is summoned.
        let effects = bwl.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_NEFARIAN
        )));
    }

    #[test]
    fn the_razorgore_egg_event_spews_defender_waves_and_resets_on_a_wipe() {
        // Arrange — a generator and Razorgore are present; the egg event begins.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_MONSTER_GENERATOR, ObjectGuid::EMPTY, at(1.0));
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(2.0));
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act / Assert — the first wave spews defenders after the opening 40 s.
        bwl.update(RAZORGORE_DEFENSE_FIRST_MS);
        let wave = bwl.take_effects();
        assert!(
            wave.iter()
                .any(|e| matches!(e, MapEffect::SummonZoneCombatant { .. })),
            "the egg event should spawn a defender wave"
        );

        // A wipe schedules the 30 s respawn of Razorgore and the eggs.
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_FAIL);
        let _ = bwl.take_effects();
        bwl.update(RAZORGORE_RESET_MS);
        let reset = bwl.take_effects();
        assert!(
            reset
                .iter()
                .any(|e| matches!(e, MapEffect::RespawnCreature(_))),
            "the wipe-reset should respawn Razorgore"
        );
    }

    #[test]
    fn destroying_every_egg_frees_razorgore() {
        // Arrange — Grethok guards three eggs and Razorgore.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(0.0));
        for egg in 1..=3 {
            bwl.on_object_create(GO_BLACK_DRAGON_EGG, ObjectGuid::from_raw(egg));
        }
        // The orb is locked until Grethok dies.
        assert_eq!(bwl.get_data(DATA_ORB_READY), 0);
        bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);
        assert_eq!(bwl.get_data(DATA_ORB_READY), 1);

        // Act — the possessed Razorgore shatters all three eggs.
        for _ in 0..3 {
            bwl.set_data(DATA_EGG_DESTROYED, 1);
        }

        // Assert — he is marked SPECIAL and signalled to break free and fight.
        assert_eq!(bwl.get_data(TYPE_RAZORGORE), super::ENCOUNTER_SPECIAL);
        let effects = bwl.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::NotifyCreature { event, .. } if *event == EVENT_RAZORGORE_RELEASE
        )));
    }

    #[test]
    fn grethoks_death_unlocks_the_orb_and_egg_completion_relocks_it() {
        // Arrange — Grethok guards three eggs and Razorgore; the orb starts locked.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(0.0));
        for egg in 1..=3 {
            bwl.on_object_create(GO_BLACK_DRAGON_EGG, ObjectGuid::from_raw(egg));
        }
        let _ = bwl.take_effects();

        // Act — the orb keeper falls.
        bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);

        // Assert — the client-side NO_INTERACT gate is physically cleared so the orb is usable.
        // Without this the client greys the orb out and never sends CMSG_GAMEOBJECT_USE.
        let unlocked = bwl.take_effects();
        assert!(
            unlocked.contains(&MapEffect::SetGameObjectFlag {
                entry: GO_ORB_OF_DOMINATION,
                flag: GO_FLAG_NO_INTERACT,
                on: false,
            }),
            "Grethok's death must clear the orb's NO_INTERACT flag: {unlocked:?}"
        );

        // Act — the possessed Razorgore shatters every egg, ending the possess phase.
        for _ in 0..3 {
            bwl.set_data(DATA_EGG_DESTROYED, 1);
        }

        // Assert — the orb re-locks when the last egg is gone.
        let relocked = bwl.take_effects();
        assert!(
            relocked.contains(&MapEffect::SetGameObjectFlag {
                entry: GO_ORB_OF_DOMINATION,
                flag: GO_FLAG_NO_INTERACT,
                on: true,
            }),
            "destroying every egg must re-lock the orb: {relocked:?}"
        );
    }

    #[test]
    fn wiping_the_egg_event_relocks_the_orb() {
        // Arrange — Grethok is dead and the orb is unlocked.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(0.0));
        bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);
        let _ = bwl.take_effects();

        // Act — the raid wipes.
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_FAIL);

        // Assert — the orb re-locks until the respawned Grethok is re-slain.
        let relocked = bwl.take_effects();
        assert!(
            relocked.contains(&MapEffect::SetGameObjectFlag {
                entry: GO_ORB_OF_DOMINATION,
                flag: GO_FLAG_NO_INTERACT,
                on: true,
            }),
            "a wipe must re-lock the orb: {relocked:?}"
        );
    }

    #[test]
    fn pulling_grethok_starts_the_egg_event() {
        // Arrange — a generator stands ready in the egg room.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_MONSTER_GENERATOR, ObjectGuid::EMPTY, at(1.0));

        // Act — a raider pulls Grethok the Controller.
        bwl.on_creature_enter_combat(NPC_GRETHOK_CONTROLLER, ObjectGuid::from_raw(7));

        // Assert — the event is running: the main gate shut and the first defender wave spews
        // after the opening 40 s.
        assert_eq!(bwl.get_data(TYPE_RAZORGORE), ENCOUNTER_IN_PROGRESS);
        assert!(
            bwl.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_DOOR_RAZORGORE_ENTER))
        );
        bwl.update(RAZORGORE_DEFENSE_FIRST_MS);
        let wave = bwl.take_effects();
        assert!(
            wave.iter()
                .any(|e| matches!(e, MapEffect::SummonZoneCombatant { .. }))
        );
        // Every defender charges the raid as it lands, leaves no loot, and its corpse is gone 5 s
        // after it dies. upstream: `OnCreatureRespawn`'s Monster Generator arm (`SetNoLoot(true)`,
        // `SetCorpseDelay(5)`, `SetInCombatWithZone()`).
        assert!(wave.iter().all(|e| match e {
            MapEffect::SummonZoneCombatant {
                corpse_ms, no_loot, ..
            } => *corpse_ms == 5_000 && *no_loot,
            MapEffect::SummonCreatureAt { .. } => false,
            _ => true,
        }));
    }

    #[test]
    fn a_wipe_dismisses_the_defenders_and_resets_the_egg_tally() {
        // Arrange — the egg event runs: three eggs, two defenders landed, two eggs broken.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(0.0));
        for egg in 1..=3 {
            bwl.on_object_create(GO_BLACK_DRAGON_EGG, ObjectGuid::from_raw(egg));
        }
        bwl.on_creature_enter_combat(NPC_GRETHOK_CONTROLLER, ObjectGuid::from_raw(7));
        bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);
        bwl.on_creature_create(NPC_BLACKWING_LEGIONNAIRE, ObjectGuid::from_raw(10), at(1.0));
        bwl.on_creature_create(NPC_DRAGONSPAWN, ObjectGuid::from_raw(11), at(2.0));
        for _ in 0..2 {
            bwl.set_data(DATA_EGG_DESTROYED, 1);
        }
        let _ = bwl.take_effects();

        // Act — the raid wipes.
        bwl.set_data(TYPE_RAZORGORE, ENCOUNTER_FAIL);

        // Assert — both live defenders are force-despawned, the orb locks again, and the
        // half-broken tally is gone: after the reset respawn re-registers the same three eggs
        // (no double count), exactly three fresh breaks free Razorgore.
        let on_fail = bwl.take_effects();
        for defender in [10, 11] {
            assert!(
                on_fail.contains(&MapEffect::ForcedDespawnCreature(ObjectGuid::from_raw(
                    defender
                ))),
                "defender {defender} should be despawned on FAIL"
            );
        }
        assert_eq!(bwl.get_data(DATA_ORB_READY), 0);
        bwl.update(RAZORGORE_RESET_MS);
        let _ = bwl.take_effects();
        for egg in 1..=3 {
            bwl.on_object_create(GO_BLACK_DRAGON_EGG, ObjectGuid::from_raw(egg));
        }
        for _ in 0..3 {
            bwl.set_data(DATA_EGG_DESTROYED, 1);
        }
        assert_eq!(
            bwl.get_data(TYPE_RAZORGORE),
            ENCOUNTER_SPECIAL,
            "three eggs (not 3 + the pre-wipe 2) should end the retry's egg phase"
        );
    }

    #[test]
    fn freeing_razorgore_dismisses_the_defenders_and_shuts_off_the_orb() {
        // Arrange — one egg left, a defender still swinging, the orb live.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_RAZORGORE, ObjectGuid::EMPTY, at(0.0));
        bwl.on_object_create(GO_BLACK_DRAGON_EGG, ObjectGuid::from_raw(1));
        bwl.on_creature_death(NPC_GRETHOK_CONTROLLER, ObjectGuid::EMPTY);
        bwl.on_creature_create(NPC_BLACKWING_LEGIONNAIRE, ObjectGuid::from_raw(10), at(1.0));
        let _ = bwl.take_effects();

        // Act — the last egg breaks.
        bwl.set_data(DATA_EGG_DESTROYED, 1);

        // Assert — the defenders flee (a delayed despawn) and the orb goes dark.
        let effects = bwl.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::DespawnCreatureAfter { guid, delay_ms: 10_000 }
                if *guid == ObjectGuid::from_raw(10)
        )));
        assert_eq!(bwl.get_data(DATA_ORB_READY), 0);

        // upstream calls `EnterEvadeMode()` and THEN `ForcedDespawn(10000)` — two calls, in that
        // order. `ForcedDespawn(delay)` only queues the despawn event, so without the evade the
        // wave keeps swinging at the raid for the whole 10 s.
        let evade_at = effects
            .iter()
            .position(|e| matches!(e, MapEffect::EvadeCreature(guid) if *guid == ObjectGuid::from_raw(10)))
            .expect("the freed defenders must break off combat, not just be queued for despawn");
        let despawn_at = effects
            .iter()
            .position(|e| matches!(
                e,
                MapEffect::DespawnCreatureAfter { guid, .. } if *guid == ObjectGuid::from_raw(10)
            ))
            .expect("delayed despawn present");
        assert!(evade_at < despawn_at, "the evade precedes the despawn");
    }

    #[test]
    fn phase_two_dismisses_the_drakonid_spawners() {
        // Arrange — the Nefarian event runs with a live tunnel spawner.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(DRAKONID_SPAWNERS[0], ObjectGuid::from_raw(50), at(1.0));
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act — the drakonid quota falls, opening phase 2.
        for _ in 0..MAX_DRAKONID_SUMMONS {
            bwl.on_creature_death(DRAKONID_ENTRIES[0], ObjectGuid::EMPTY);
        }

        // Assert — the spawner is despawned so the flood stops for the Nefarian fight, but the
        // phase transition is not a full cleanup (the bone piles stay for the Bone Constructs).
        let on_phase_two = bwl.take_effects();
        assert!(on_phase_two.contains(&MapEffect::ForcedDespawnCreature(ObjectGuid::from_raw(50))));
        assert!(!on_phase_two.contains(&MapEffect::DespawnGameObject {
            entry: GO_DRAKONID_BONES,
        }));
    }

    #[test]
    fn a_phase_two_wipe_cleans_the_stage_and_respawns_nefarius() {
        // Arrange — the event runs to phase 2, dismissing Nefarius as Nefarian descends; a
        // leftover drakonid still stands.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, ObjectGuid::from_raw(60), at(0.0));
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        bwl.on_creature_create(DRAKONID_ENTRIES[1], ObjectGuid::from_raw(61), at(1.0));
        for _ in 0..MAX_DRAKONID_SUMMONS {
            bwl.on_creature_death(DRAKONID_ENTRIES[0], ObjectGuid::EMPTY);
        }
        bwl.update(5_000);
        let _ = bwl.take_effects();

        // Act — the raid wipes on Nefarian.
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_FAIL);

        // Assert — the leftover drakonid is despawned, the bone piles are swept, and Nefarius
        // returns for a restart.
        let on_fail = bwl.take_effects();
        assert!(on_fail.contains(&MapEffect::ForcedDespawnCreature(ObjectGuid::from_raw(61))));
        assert!(on_fail.contains(&MapEffect::DespawnGameObject {
            entry: GO_DRAKONID_BONES,
        }));
        assert!(on_fail.contains(&MapEffect::RespawnCreature(ObjectGuid::from_raw(60))));

        // And the dead-drakonid tally restarted: one short of the quota does not re-open phase 2.
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        for _ in 0..(MAX_DRAKONID_SUMMONS - 1) {
            bwl.on_creature_death(DRAKONID_ENTRIES[0], ObjectGuid::EMPTY);
        }
        assert_eq!(
            bwl.get_data(TYPE_NEFARIAN),
            ENCOUNTER_IN_PROGRESS,
            "the wipe should have zeroed the dead-drakonid count"
        );
    }

    #[test]
    fn a_phase_one_wipe_leaves_the_live_nefarius_standing() {
        // Arrange — Nefarius runs phase 1 (he is never dismissed).
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, ObjectGuid::from_raw(60), at(0.0));
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act — the raid wipes in phase 1 (Nefarius evades → FAIL).
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_FAIL);

        // Assert — no respawn is queued for a Nefarius who never left.
        assert!(
            !bwl.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::RespawnCreature(_)))
        );
    }

    #[test]
    fn the_intro_summon_does_not_clobber_the_world_nefarius() {
        // Arrange — the world Nefarius registers first; the Vael intro later summons a second one.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, ObjectGuid::from_raw(60), at(0.0));
        bwl.on_creature_create(NPC_LORD_VICTOR_NEFARIUS, ObjectGuid::from_raw(61), at(1.0));

        // Act — the event runs to a phase-2 wipe.
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_IN_PROGRESS);
        for _ in 0..MAX_DRAKONID_SUMMONS {
            bwl.on_creature_death(DRAKONID_ENTRIES[0], ObjectGuid::EMPTY);
        }
        bwl.update(5_000);
        let _ = bwl.take_effects();
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_FAIL);

        // Assert — the respawn targets the world spawn, not the cinematic summon.
        assert!(
            bwl.take_effects()
                .contains(&MapEffect::RespawnCreature(ObjectGuid::from_raw(60)))
        );
    }

    #[test]
    fn nefarians_death_completes_a_running_scepter_quest() {
        // Arrange — the Scepter clock is running (quest 8730 accepted at Vael).
        let mut bwl = InstanceBlackwingLair::default();
        bwl.set_data(TYPE_QUEST_SCEPTER, ENCOUNTER_IN_PROGRESS);
        let _ = bwl.take_effects();

        // Act — Nefarian falls inside the 5-hour window.
        bwl.set_data(TYPE_NEFARIAN, ENCOUNTER_DONE);

        // Assert — the quest step completes and the taunt clock is stopped.
        assert_eq!(bwl.get_data(TYPE_QUEST_SCEPTER), ENCOUNTER_DONE);
        bwl.update(SCEPTER_START_MS);
        assert!(
            !bwl.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::MonsterScriptText { .. })),
            "the scepter taunt clock should be stopped once the quest is done"
        );
    }

    #[test]
    fn crossing_the_vael_areatrigger_starts_the_intro_once() {
        // Arrange — Vaelastrasz stands in his room.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.on_creature_create(NPC_VAELASTRASZ, ObjectGuid::from_raw(70), at(0.0));

        // Act — the first player crosses the intro trigger.
        bwl.on_area_trigger(
            AREATRIGGER_VAEL_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — Vael's AI is told to begin the corruption intro.
        assert!(bwl.take_effects().contains(&MapEffect::NotifyCreature {
            target: ObjectGuid::from_raw(70),
            sender: ObjectGuid::EMPTY,
            event: EVENT_VAEL_BEGIN_INTRO,
        }));

        // The AI's first act raises the slot to SPECIAL; later crossings do nothing.
        bwl.set_data(TYPE_VAELASTRASZ, ENCOUNTER_SPECIAL);
        let _ = bwl.take_effects();
        bwl.on_area_trigger(
            AREATRIGGER_VAEL_INTRO,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(bwl.take_effects().is_empty());
    }

    #[test]
    fn the_scepter_quest_clock_taunts_then_fails() {
        // Arrange — accepting the Scepter quest starts the 5-hour taunt clock.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.set_data(TYPE_QUEST_SCEPTER, ENCOUNTER_IN_PROGRESS);

        // Act / Assert — the opener taunt fires as Nefarius after the 2 s lead-in.
        bwl.update(SCEPTER_START_MS);
        let opener = bwl.take_effects();
        assert!(opener.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText { entry, text_id }
                if *entry == NPC_LORD_VICTOR_NEFARIUS && *text_id == YELL_REDSHARD_TAUNT_1
        )));

        // Drive the remaining marks (2 h / 2 h / 30 m / 30 m) to the failure step.
        bwl.update(SCEPTER_TWO_HOURS_MS);
        bwl.update(SCEPTER_TWO_HOURS_MS);
        bwl.update(SCEPTER_THIRTY_MIN_MS);
        bwl.update(SCEPTER_THIRTY_MIN_MS);

        // Assert — the quest has failed.
        assert_eq!(bwl.get_data(TYPE_QUEST_SCEPTER), ENCOUNTER_FAIL);
    }

    /// A server stopped mid-fight must not restore a running encounter: the save/load round trip
    /// coerces `IN_PROGRESS` back to `NOT_STARTED` (the clamp lives in `decode_instance_data`, which
    /// every `restore_state` is fed from), while DONE progress survives.
    /// upstream: `instance_blackwing_lair::Load`'s `if (i == IN_PROGRESS) i = NOT_STARTED` loop.
    #[test]
    fn a_crash_mid_razorgore_restores_the_slot_as_not_started() {
        // Arrange — Vaelastrasz is down and the Razorgore event is running when the server stops.
        let mut bwl = InstanceBlackwingLair::default();
        bwl.set_data(TYPE_VAELASTRASZ, ENCOUNTER_DONE);
        bwl.on_creature_enter_combat(NPC_GRETHOK_CONTROLLER, ObjectGuid::from_raw(7));
        assert_eq!(bwl.get_data(TYPE_RAZORGORE), ENCOUNTER_IN_PROGRESS);
        let saved = encode_instance_data(
            &bwl.persisted_state()
                .expect("blackwing lair persists its encounter slots"),
        );

        // Act — the instance is recreated from `instance.data` after the restart.
        let mut restored = InstanceBlackwingLair::default();
        restored.restore_state(&decode_instance_data(&saved));

        // Assert — the interrupted encounter restarts, the finished one stays finished.
        assert_eq!(restored.get_data(TYPE_RAZORGORE), ENCOUNTER_NOT_STARTED);
        assert_eq!(restored.get_data(TYPE_VAELASTRASZ), ENCOUNTER_DONE);

        // The clamp is the decoder's job, exactly as upstream puts it in `Load` and not in the
        // instance's own bookkeeping: the raw saved slots still carry the mid-fight state.
        let mut verbatim = InstanceBlackwingLair::default();
        verbatim.restore_state(
            &saved
                .split_whitespace()
                .map(|token| token.parse::<u32>().unwrap_or_default())
                .collect::<Vec<_>>(),
        );
        assert_eq!(verbatim.get_data(TYPE_RAZORGORE), ENCOUNTER_IN_PROGRESS);
    }

    /// Each of the twenty selection events names exactly one slot and one value, and the four ranges
    /// do not overlap. Getting a range boundary wrong would pin a breath spell into a tunnel slot
    /// (Nefarian would try to summon creature 23187) or vice versa.
    /// upstream: the `switch (uiEventId)` tables in `InitiateBreath` / `InitiateDrakonid`.
    #[test]
    fn every_selection_event_maps_to_its_own_slot_and_value() {
        // Arrange / Act / Assert — the four five-wide ranges, ends included.
        assert_eq!(
            chromatic_selection(8446),
            Some((TYPE_CHROMA_LBREATH, 23_187))
        );
        assert_eq!(
            chromatic_selection(8450),
            Some((TYPE_CHROMA_LBREATH, 23_315))
        );
        assert_eq!(
            chromatic_selection(8451),
            Some((TYPE_CHROMA_RBREATH, 23_189))
        );
        assert_eq!(
            chromatic_selection(8455),
            Some((TYPE_CHROMA_RBREATH, 23_316))
        );
        assert_eq!(chromatic_selection(8520), Some((TYPE_NEFA_LTUNNEL, 14_307)));
        assert_eq!(chromatic_selection(8524), Some((TYPE_NEFA_LTUNNEL, 14_312)));
        assert_eq!(chromatic_selection(8525), Some((TYPE_NEFA_RTUNNEL, 14_307)));
        assert_eq!(chromatic_selection(8529), Some((TYPE_NEFA_RTUNNEL, 14_312)));

        // …and nothing outside them.
        assert_eq!(chromatic_selection(8445), None);
        assert_eq!(chromatic_selection(8456), None);
        assert_eq!(chromatic_selection(8519), None);
        assert_eq!(chromatic_selection(8530), None);
    }

    /// The lockout's pair is always two DIFFERENT choices — Chromaggus never ends up breathing the
    /// same element from both heads, and Nefarian never opens two tunnels of the same flight.
    /// upstream: `leftX = (rightX + urand(1, 4)) % 5`, which can never land back on `rightX`.
    #[test]
    fn the_rolled_pair_is_never_the_same_choice_twice() {
        // Arrange / Act — the roll is random, so sample it enough to catch a broken modulus.
        for _ in 0..1_000 {
            let (left, right) = roll_distinct_pair();

            // Assert — both in range, and distinct.
            assert!(
                left < 5 && right < 5,
                "both indices index the five-wide table"
            );
            assert_ne!(left, right, "the two halves must be different choices");
        }
    }

    /// A slot the lockout has already pinned is never re-rolled: the second Chromaggus of the week
    /// (or a re-pull after a wipe) keeps the first breath pair.
    /// upstream: `if (GetData(TYPE_CHROMA_LBREATH) == NOT_STARTED) SetData(...)`.
    #[test]
    fn a_pinned_selection_slot_survives_a_second_roll() {
        // Arrange — the lockout already chose Frost Burn for the left head.
        let mut bwl = InstanceBlackwingLair::default();
        let (slot, first) = chromatic_selection(8446).expect("8446 is a left-breath event");
        bwl.set_data(slot, first);

        // Act — a later roll picks Ignite Flesh instead, but only writes an untouched slot.
        let (_, second) = chromatic_selection(8450).expect("8450 is a left-breath event");
        if bwl.get_data(slot) == ENCOUNTER_NOT_STARTED {
            bwl.set_data(slot, second);
        }

        // Assert — the first choice stands, and it rides the saved state.
        assert_eq!(bwl.get_data(slot), first);
        let saved = encode_instance_data(
            &bwl.persisted_state()
                .expect("blackwing lair persists its encounter slots"),
        );
        let mut restored = InstanceBlackwingLair::default();
        restored.restore_state(&decode_instance_data(&saved));
        assert_eq!(
            restored.get_data(slot),
            first,
            "the lockout's breath choice must survive a restart",
        );
    }
}

#[cfg(test)]
mod active_tests {
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{MapEffect, MapScript};

    use super::{InstanceBlackwingLair, NPC_NEFARIAN};

    /// Nefarian lands as an active object. upstream: `blackwing_lair.cpp` —
    /// `nefarius->SummonCreature(NPC_NEFARIAN, …, TEMPSPAWN_DEAD_DESPAWN, 0, true)`.
    #[test]
    fn nefarian_lands_as_an_active_object() {
        // Arrange
        let mut bwl = InstanceBlackwingLair::default();
        let nefarian = ObjectGuid::from_raw(88);

        // Act
        bwl.on_creature_create(
            NPC_NEFARIAN,
            nefarian,
            Position {
                map: 469,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
        );

        // Assert
        assert!(
            bwl.take_effects()
                .contains(&MapEffect::MakeActiveObject(nefarian))
        );
    }
}

#[cfg(test)]
mod razorgore_walk_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{NPC_RAZORGORE, RazorgoreAi};

    /// Razorgore runs. upstream: `boss_razorgore.cpp` `boss_razorgoreAI` constructor —
    /// `m_creature->SetWalk(false)`.
    #[tokio::test]
    async fn razorgore_runs() {
        let mut map = ScriptHarness::new();
        let razorgore = map.spawn_scripted(NPC_RAZORGORE, Box::<RazorgoreAi>::default(), |_| {});
        assert!(map.runs_by_default(razorgore));
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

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

    /// Razorgore's and Nefarian's self-buffs go out only while they lack them.
    /// upstream: `boss_razorgore.cpp` `Reset` (`DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK,
    /// CAST_AURA_NOT_PRESENT | CAST_TRIGGERED)`), `boss_nefarian.cpp` `JustRespawned`
    /// (`SPELL_SPEED_BURST`, `SPELL_DOUBLE_ATTACK`, `SPELL_SHADOW_FLAME_PASSIVE`: `CAST_TRIGGERED |
    /// CAST_AURA_NOT_PRESENT`)
    #[tokio::test]
    async fn blackwing_lair_buffs_are_cast_only_while_absent() {
        type Cast = fn(&mut ScriptCtx<'_>);
        let cases: [(u32, Cast); 4] = [
            (SPELL_RAZ_DOUBLE_ATTACK, |ctx| {
                RazorgoreAi::default().reset(ctx);
            }),
            (SPELL_SPEED_BURST, |ctx| {
                NefarianAi::default().just_respawned(ctx);
            }),
            (SPELL_NEF_DOUBLE_ATTACK, |ctx| {
                NefarianAi::default().just_respawned(ctx);
            }),
            (SPELL_SHADOW_FLAME_PASSIVE, |ctx| {
                NefarianAi::default().just_respawned(ctx);
            }),
        ];
        for (spell, cast) in cases {
            let mut map = ScriptHarness::new()
                .with_map_id(469, 1)
                .with_spells([visible_self_aura(spell)]);
            let player = map.spawn_player();
            let unit = map.spawn_creature(NPC_NEFARIAN, |_| {});
            map.apply_aura(unit, unit, spell);
            let _ = map.sent_opcodes(player);

            cast(&mut map.ctx(unit));

            assert!(
                map.spell_go_targets(player, spell).is_empty(),
                "{spell}: the aura already up keeps the cast from going out"
            );
        }
    }

    /// Chromaggus's breath selection, Victor Nefarius's tunnel selection and the Orb of
    /// Domination's explosion are untriggered casts: announced with `SMSG_SPELL_START`.
    /// upstream: `boss_chromaggus.cpp` ctor (`DoCastSpellIfCan(nullptr, SPELL_BREATH_SELECTION)`),
    /// `boss_victor_nefarius.cpp` ctor (`m_creature->CastSpell(nullptr, SPELL_TUNNEL_SELECTION,
    /// TRIGGERED_NONE)`), `boss_razorgore.cpp` `npc_blackwing_orbAI::SpellHit`
    /// (`m_creature->CastSpell(m_creature, SPELL_EXPLODE_ORB, TRIGGERED_IGNORE_UNATTACKABLE_FLAG)`)
    #[tokio::test]
    async fn blackwing_lair_scene_casts_are_untriggered() {
        // Chromaggus.
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([visible_self_aura(SPELL_BREATH_SELECTION)]);
        let player = map.spawn_player();
        let chromaggus = map.spawn_creature(14_020, |_| {});
        let _ = map.sent_opcodes(player);
        ChromaggusAi::default().on_ai_init(&mut map.ctx(chromaggus));
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Breath Selection is announced"
        );

        // Victor Nefarius, ahead of his Shadowblink.
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([visible_self_aura(SPELL_TUNNEL_SELECTION)]);
        let player = map.spawn_player();
        let nefarius = map.spawn_creature(10_162, |_| {});
        let _ = map.sent_opcodes(player);
        VictorNefariusAi::default().begin_combat(&mut map.ctx(nefarius));
        assert_eq!(
            map.aura_casters(nefarius, SPELL_TUNNEL_SELECTION),
            vec![nefarius],
            "the selection goes out"
        );
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Tunnel Selection is announced"
        );

        // The orb, as Razorgore's room explosion hits it.
        let mut map = ScriptHarness::new()
            .with_map_id(469, 1)
            .with_spells([visible_self_aura(SPELL_EXPLODE_ORB)]);
        let player = map.spawn_player();
        let orb = map.spawn_creature(NPC_BLACKWING_ORB_TRIGGER, |_| {});
        let _ = map.sent_opcodes(player);
        BlackwingOrbAi.spell_hit(&mut map.ctx(orb), orb, SPELL_RAZORGORE_ROOM_EXPLOSION);
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Explode Orb is announced"
        );
    }
}
