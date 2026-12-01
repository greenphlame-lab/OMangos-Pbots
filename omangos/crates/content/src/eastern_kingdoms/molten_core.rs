//! Molten Core boss scripts (the C++ `molten_core/` tree).
//!
//! Ports five Molten Core bosses plus the Flamewaker Priest add:
//! - **Lucifron** (`boss_lucifron`): Impending Doom, Lucifron's Curse, Shadow Shock.
//! - **Gehennas** (`boss_gehennas`): Gehennas' Curse, Rain of Fire, two Shadow Bolts.
//! - **Magmadar** (`boss_magmadar`): a Magma Spit self-buff, Frenzy, Panic, and two Lava Bombs
//!   (one for non-mana targets, one for mana targets).
//! - **Baron Geddon** (`boss_baron_geddon`): Inferno, Ignite Mana, Living Bomb, and a one-shot
//!   Armageddon detonation at 2% health.
//! - **Sulfuron Harbinger** (`boss_sulfuron`) + **Flamewaker Priest** (`mob_flamewaker_priest`):
//!   the harbinger's shouts/Inspire/Hand of Ragnaros/Flame Spear and the priests' Dark Strike,
//!   Dark Mending, Shadow Word: Pain, and Immolate.
//! - **Shazzrah** (`boss_shazzrah`): Arcane Explosion, Shazzrah's Curse, Counterspell, Magic
//!   Grounding, and Gate of Shazzrah (a blink to a random foe).
//! - **Golemagg the Incinerator** (`boss_golemagg`) + **Core Rager** (`mob_core_rager`): self-buffs,
//!   Pyroblast, and Earthquakes below 10% health; his two Core Ragers Mangle and full-heal below
//!   half health, held unkillable by death prevention until his death signals them to suicide (a
//!   Quiet Suicide instakill, the engine's new `SPELL_EFFECT_INSTAKILL`).
//! - **Garr** (`boss_garr`) + **Firesworn** (`mob_firesworn`): Antimagic Pulse, Magma Shackles,
//!   and Massive Eruption; each Firesworn death enrages Garr (the link rides `spell_hit`).
//!
//! - **`instance_molten_core`** (map 409) + **Majordomo Executus** (`boss_majordomo`): each boss
//!   sets its encounter slot, and dousing a rune (the `go_molten_core_rune` GO-use) marks its boss
//!   `SPECIAL`. Once all seven rune bosses are doused the instance summons Majordomo, who guards
//!   himself with eight Flamewakers, cannot be killed (death prevention), runs his reflection-shield
//!   / teleport / Aegis combat, and **submits** — turning friendly and completing the encounter —
//!   when all eight adds die — then plays his defeat speech, teleports to Ragnaros's lair, and opens
//!   his gossip. Talking to him there walks the three-page summon dialogue and runs the summon outro
//!   (speeches → summon Ragnaros → the Elemental Fire that triggers Ragnaros's arrival). A rune only
//!   accepts its douse once its boss is dead; Majordomo's defeat (re)spawns the Cache of the
//!   Firelord; and a player entering a saved instance with all runes doused re-summons Majordomo —
//!   at the fight spot while undefeated, else friendly at Ragnaros's lair (so a Ragnaros-pending
//!   lockout survives a reload). **Deferred**: the rune flame-circle removal is a verified
//!   data-block (`GO_CIRCLE_*` have no spawns); the lava splash/steam outro visuals.
//! - **Ragnaros** (`boss_ragnaros`): the stationary fire lord — his emerged combat (Wrath of
//!   Ragnaros wiping its target's threat, Might of Ragnaros on a mana-user, Magma Blast when no one
//!   is in melee, Lava Burst) cycling every 3 minutes with a submerge phase that rings him with
//!   eight Sons of Flame and re-emerges once they die (or after 90 s); he is summoned (immune) by
//!   Majordomo's outro and his arrival fires when that outro's Elemental Fire kills Majordomo. With
//!   that, **all ten Molten Core bosses are ported end to end.**
//!
//! The remaining bosses set their encounter slot via `map_set_data` (now live with the instance),
//! and release it on a wipe from `JustReachedHome` (`FAIL`, or `NOT_STARTED` for Magmadar, Geddon
//! and Shazzrah).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/molten_core/`
//! [`boss_lucifron`], [`boss_gehennas`], [`boss_magmadar`], [`boss_baron_geddon`],
//! [`boss_sulfuron_harbinger`], [`boss_shazzrah`], [`boss_golemagg`], [`boss_garr`],
//! [`boss_majordomo_executus`], [`boss_ragnaros`], [`instance_molten_core`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, GoUseScript, GossipRowId, MapEffect, MapScript,
    PeriodicTriggerAction, SpellScript, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

use crate::base::combat_ai::{KillReaction, OnKillReactions};
use world_core::ai::cast_flag;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// Fire Blossom (19636) redirects its periodic damage trigger to a random attacker.
///
/// Unlike most periodic-trigger scripts, this leaves spell 19637 intact: only the target changes.
/// If the caster has no living attackers, the normal trigger target remains in effect.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/molten_core`/
/// `molten_coreScripts.cpp` [`FireBlossom`].
pub struct FireBlossom;

impl AuraScript for FireBlossom {
    fn periodic_trigger_action(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
    ) -> PeriodicTriggerAction {
        // The C++ script selects from `data.caster`'s threat list and simply returns when that
        // list is empty, leaving the pre-selected trigger target in place.
        ctx.random_attacker_of(caster).map_or(
            PeriodicTriggerAction::Default,
            PeriodicTriggerAction::Redirect,
        )
    }
}

/// upstream: the `SPELL_*` of `boss_lucifron` + its `TYPE_LUCIFRON` slot.
const TYPE_LUCIFRON: u32 = 0;
const SPELL_SHADOW_SHOCK: u32 = 19_460;
const SPELL_IMPENDING_DOOM: u32 = 19_702;
const SPELL_LUCIFRON_CURSE: u32 = 19_703;

/// upstream: `boss_lucifronAI`.
// Every field is a `_ms` ability timer; the uniform suffix is the clearest naming here.
#[expect(clippy::struct_field_names)]
pub struct LucifronAi {
    impending_doom_ms: u32,
    lucifron_curse_ms: u32,
    shadow_shock_ms: u32,
}

impl Default for LucifronAi {
    fn default() -> Self {
        LucifronAi {
            impending_doom_ms: urand(5_000, 10_000),
            lucifron_curse_ms: urand(10_000, 15_000),
            shadow_shock_ms: urand(3_000, 6_000),
        }
    }
}

impl CreatureScript for LucifronAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = LucifronAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_LUCIFRON, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_LUCIFRON, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_lucifron.cpp` `JustReachedHome` →
    /// `SetData(TYPE_LUCIFRON, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_LUCIFRON, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Impending Doom (a delayed AoE curse).
        if self.impending_doom_ms <= diff {
            if ctx.cast(me, SPELL_IMPENDING_DOOM) {
                self.impending_doom_ms = urand(20_000, 25_000);
            }
        } else {
            self.impending_doom_ms -= diff;
        }
        // Lucifron's Curse.
        if self.lucifron_curse_ms <= diff {
            if ctx.cast(me, SPELL_LUCIFRON_CURSE) {
                self.lucifron_curse_ms = urand(20_000, 25_000);
            }
        } else {
            self.lucifron_curse_ms -= diff;
        }
        // Shadow Shock on the tank.
        if self.shadow_shock_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SHADOW_SHOCK)
            {
                self.shadow_shock_ms = urand(3_000, 6_000);
            }
        } else {
            self.shadow_shock_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_gehennas` + its `TYPE_GEHENNAS` slot.
const TYPE_GEHENNAS: u32 = 2;
const SPELL_GEHENNAS_CURSE: u32 = 19_716;
const SPELL_RAIN_OF_FIRE: u32 = 19_717;
const SPELL_SHADOW_BOLT_RANDOM: u32 = 19_729;
const SPELL_SHADOW_BOLT_TARGET: u32 = 19_728;

/// upstream: `boss_gehennasAI`.
// Every field is a `_ms` ability timer; the uniform suffix is the clearest naming here.
#[expect(clippy::struct_field_names)]
pub struct GehennasAi {
    curse_ms: u32,
    rain_of_fire_ms: u32,
    shadow_bolt_random_ms: u32,
    shadow_bolt_target_ms: u32,
}

impl Default for GehennasAi {
    fn default() -> Self {
        GehennasAi {
            curse_ms: urand(5_000, 10_000),
            rain_of_fire_ms: urand(6_000, 12_000),
            shadow_bolt_random_ms: urand(3_000, 6_000),
            shadow_bolt_target_ms: urand(3_000, 6_000),
        }
    }
}

impl CreatureScript for GehennasAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GehennasAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GEHENNAS, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GEHENNAS, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_gehennas.cpp` `JustReachedHome` →
    /// `SetData(TYPE_GEHENNAS, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GEHENNAS, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Gehennas' Curse (an AoE healing-reduction curse).
        if self.curse_ms <= diff {
            if ctx.cast(me, SPELL_GEHENNAS_CURSE) {
                self.curse_ms = urand(25_000, 30_000);
            }
        } else {
            self.curse_ms -= diff;
        }
        // Rain of Fire on a random foe.
        if self.rain_of_fire_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_RAIN_OF_FIRE)
            {
                self.rain_of_fire_ms = urand(6_000, 12_000);
            }
        } else {
            self.rain_of_fire_ms -= diff;
        }
        // Shadow Bolt on a random foe.
        if self.shadow_bolt_random_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SHADOW_BOLT_RANDOM)
            {
                self.shadow_bolt_random_ms = urand(3_000, 6_000);
            }
        } else {
            self.shadow_bolt_random_ms -= diff;
        }
        // Shadow Bolt on the tank.
        if self.shadow_bolt_target_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SHADOW_BOLT_TARGET)
            {
                self.shadow_bolt_target_ms = urand(3_000, 6_000);
            }
        } else {
            self.shadow_bolt_target_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` / emote of `boss_magmadar` + its `TYPE_MAGMADAR` slot.
const TYPE_MAGMADAR: u32 = 1;
const EMOTE_GENERIC_FRENZY_KILL: i32 = -1_000_001;
const SPELL_FRENZY: u32 = 19_451;
/// A self-buff Magmadar wears for the whole fight. upstream: `SPELL_MAGMASPIT`.
const SPELL_MAGMA_SPIT: u32 = 19_449;
const SPELL_PANIC: u32 = 19_408;
const SPELL_LAVABOMB: u32 = 19_411;
const SPELL_LAVABOMB_MANA: u32 = 20_474;

/// upstream: `boss_magmadarAI`.
// Every field is a `_ms` ability timer; the uniform suffix is the clearest naming here.
#[expect(clippy::struct_field_names)]
pub struct MagmadarAi {
    frenzy_ms: u32,
    panic_ms: u32,
    lavabomb_ms: u32,
    lavabomb_mana_ms: u32,
}

impl Default for MagmadarAi {
    fn default() -> Self {
        MagmadarAi {
            frenzy_ms: 30_000,
            panic_ms: urand(6_000, 10_000),
            lavabomb_ms: 12_000,
            lavabomb_mana_ms: 18_000,
        }
    }
}

impl CreatureScript for MagmadarAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MagmadarAi::default();
        // The Magma Spit self-buff is (re)applied whenever Magmadar resets. upstream: the Reset
        // `CAST_TRIGGERED | CAST_AURA_NOT_PRESENT` cast.
        ctx.cast_with_flags(
            None,
            SPELL_MAGMA_SPIT,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_MAGMADAR, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_MAGMADAR, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_magmadar.cpp` `JustReachedHome` →
    /// `SetData(TYPE_MAGMADAR, NOT_STARTED)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_MAGMADAR, ENCOUNTER_NOT_STARTED);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Frenzy (a haste buff), announced with the generic frenzy emote.
        if self.frenzy_ms <= diff {
            if ctx.cast(me, SPELL_FRENZY) {
                ctx.script_text(EMOTE_GENERIC_FRENZY_KILL, None);
                self.frenzy_ms = urand(15_000, 20_000);
            }
        } else {
            self.frenzy_ms -= diff;
        }
        // Panic (an AoE fear).
        if self.panic_ms <= diff {
            if ctx.cast(me, SPELL_PANIC) {
                self.panic_ms = urand(30_000, 35_000);
            }
        } else {
            self.panic_ms -= diff;
        }
        // Lava Bomb on a random non-mana target.
        if self.lavabomb_ms <= diff {
            if let Some(target) = ctx.random_non_mana_attacker()
                && ctx.cast(target, SPELL_LAVABOMB)
            {
                self.lavabomb_ms = urand(12_000, 15_000);
            }
        } else {
            self.lavabomb_ms -= diff;
        }
        // Lava Bomb on a random mana target.
        if self.lavabomb_mana_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_LAVABOMB_MANA)
            {
                self.lavabomb_mana_ms = urand(12_000, 15_000);
            }
        } else {
            self.lavabomb_mana_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` / emote of `boss_baron_geddon` + its `TYPE_GEDDON` slot.
const TYPE_GEDDON: u32 = 5;
const EMOTE_SERVICE: i32 = -1_409_000;
const SPELL_INFERNO: u32 = 19_695;
const SPELL_IGNITE_MANA: u32 = 19_659;
const SPELL_LIVING_BOMB: u32 = 20_475;
const SPELL_ARMAGEDDON: u32 = 20_478;
/// Baron Geddon detonates once he drops to this health fraction. upstream: the
/// `GetHealthPercent() <= 2.0f` timerless action.
const GEDDON_ARMAGEDDON_PCT: f32 = 0.02;

/// upstream: `boss_baron_geddonAI`.
pub struct GeddonAi {
    inferno_ms: u32,
    ignite_mana_ms: u32,
    living_bomb_ms: u32,
    /// Whether the one-shot Armageddon detonation has fired. upstream: the timerless action's
    /// `SetActionReadyStatus(false)`.
    armageddon_done: bool,
}

impl Default for GeddonAi {
    fn default() -> Self {
        GeddonAi {
            inferno_ms: 45_000,
            ignite_mana_ms: 30_000,
            living_bomb_ms: 35_000,
            armageddon_done: false,
        }
    }
}

impl CreatureScript for GeddonAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GeddonAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GEDDON, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GEDDON, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_baron_geddon.cpp` `JustReachedHome` →
    /// `SetData(TYPE_GEDDON, NOT_STARTED)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GEDDON, ENCOUNTER_NOT_STARTED);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Near death, Baron Geddon performs his last service: a single massive detonation.
        if !self.armageddon_done
            && ctx.health_pct() <= GEDDON_ARMAGEDDON_PCT
            && ctx.cast(me, SPELL_ARMAGEDDON)
        {
            ctx.script_text(EMOTE_SERVICE, None);
            self.armageddon_done = true;
        }
        // Inferno (a pulsing AoE fire aura).
        if self.inferno_ms <= diff {
            if ctx.cast(me, SPELL_INFERNO) {
                self.inferno_ms = 45_000;
            }
        } else {
            self.inferno_ms -= diff;
        }
        // Ignite Mana.
        if self.ignite_mana_ms <= diff {
            if ctx.cast(me, SPELL_IGNITE_MANA) {
                self.ignite_mana_ms = 30_000;
            }
        } else {
            self.ignite_mana_ms -= diff;
        }
        // Living Bomb on a random foe.
        if self.living_bomb_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_LIVING_BOMB)
            {
                self.living_bomb_ms = 35_000;
            }
        } else {
            self.living_bomb_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_sulfuron_harbinger` + its `TYPE_SULFURON` slot.
const TYPE_SULFURON: u32 = 7;
const SPELL_DEMORALIZING_SHOUT: u32 = 19_778;
const SPELL_INSPIRE: u32 = 19_779;
const SPELL_HAND_OF_RAGNAROS: u32 = 19_780;
const SPELL_FLAMESPEAR: u32 = 19_781;

/// upstream: `boss_sulfuronAI` — Sulfuron Harbinger leads the Flamewaker Priests: Demoralizing
/// Shout, Inspire (buffs an ally), Hand of Ragnaros, and Flame Spear. Standalone (`SetData`-only).
#[expect(clippy::struct_field_names)]
pub struct SulfuronAi {
    demoralizing_shout_ms: u32,
    inspire_ms: u32,
    hand_of_ragnaros_ms: u32,
    flame_spear_ms: u32,
}

impl Default for SulfuronAi {
    fn default() -> Self {
        SulfuronAi {
            demoralizing_shout_ms: 15_000,
            inspire_ms: 3_000,
            hand_of_ragnaros_ms: 6_000,
            flame_spear_ms: 2_000,
        }
    }
}

impl CreatureScript for SulfuronAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = SulfuronAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_SULFURON, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_SULFURON, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_sulfuron_harbinger.cpp` `JustReachedHome` →
    /// `SetData(TYPE_SULFURON, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_SULFURON, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Demoralizing Shout.
        if self.demoralizing_shout_ms <= diff {
            if ctx.cast(me, SPELL_DEMORALIZING_SHOUT) {
                self.demoralizing_shout_ms = urand(15_000, 20_000);
            }
        } else {
            self.demoralizing_shout_ms -= diff;
        }
        // Inspire a random nearby ally missing Inspire; fall back to Sulfuron when none qualifies.
        // upstream: `DoFindFriendlyMissingBuff(45.0f, SPELL_INSPIRE, false)`.
        if self.inspire_ms <= diff {
            let target = ctx
                .random_in_combat_friendly_missing_aura(45.0, SPELL_INSPIRE)
                .unwrap_or(me);
            if ctx.cast(target, SPELL_INSPIRE) {
                self.inspire_ms = 10_000;
            }
        } else {
            self.inspire_ms -= diff;
        }
        // Hand of Ragnaros (a knockback).
        if self.hand_of_ragnaros_ms <= diff {
            if ctx.cast(me, SPELL_HAND_OF_RAGNAROS) {
                self.hand_of_ragnaros_ms = urand(12_000, 15_000);
            }
        } else {
            self.hand_of_ragnaros_ms -= diff;
        }
        // Flame Spear on a random foe.
        if self.flame_spear_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_FLAMESPEAR)
            {
                self.flame_spear_ms = urand(12_000, 16_000);
            }
        } else {
            self.flame_spear_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `mob_flamewaker_priest` (Sulfuron's healer adds).
const SPELL_DARK_STRIKE: u32 = 19_777;
const SPELL_PRIEST_HEAL: u32 = 19_775;
const SPELL_PRIEST_SHADOW_WORD_PAIN: u32 = 19_776;
const SPELL_PRIEST_IMMOLATE: u32 = 20_294;

/// upstream: `mob_flamewaker_priestAI` — Dark Strike, Dark Mending (heals the lowest-health ally),
/// Shadow Word: Pain, and Immolate on random foes.
#[expect(clippy::struct_field_names)]
pub struct FlamewakerPriestAi {
    dark_strike_ms: u32,
    dark_mending_ms: u32,
    shadow_word_pain_ms: u32,
    immolate_ms: u32,
}

impl Default for FlamewakerPriestAi {
    fn default() -> Self {
        FlamewakerPriestAi {
            dark_strike_ms: 10_000,
            dark_mending_ms: urand(15_000, 30_000),
            shadow_word_pain_ms: 2_000,
            immolate_ms: 8_000,
        }
    }
}

impl CreatureScript for FlamewakerPriestAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = FlamewakerPriestAi::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Dark Strike on the tank.
        if self.dark_strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_DARK_STRIKE)
            {
                self.dark_strike_ms = urand(15_000, 18_000);
            }
        } else {
            self.dark_strike_ms -= diff;
        }
        // Dark Mending — heal the most-wounded ally.
        if self.dark_mending_ms <= diff {
            if let Some(target) = ctx.lowest_hp_friendly(60.0)
                && ctx.cast(target, SPELL_PRIEST_HEAL)
            {
                self.dark_mending_ms = urand(15_000, 20_000);
            }
        } else {
            self.dark_mending_ms -= diff;
        }
        // Shadow Word: Pain on a random foe.
        if self.shadow_word_pain_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_PRIEST_SHADOW_WORD_PAIN)
            {
                self.shadow_word_pain_ms = urand(18_000, 26_000);
            }
        } else {
            self.shadow_word_pain_ms -= diff;
        }
        // Immolate on a random foe.
        if self.immolate_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_PRIEST_IMMOLATE)
            {
                self.immolate_ms = urand(15_000, 25_000);
            }
        } else {
            self.immolate_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_shazzrah` + its `TYPE_SHAZZRAH` slot.
const TYPE_SHAZZRAH: u32 = 4;
const SPELL_ARCANE_EXPLOSION: u32 = 19_712;
const SPELL_SHAZZRAH_CURSE: u32 = 19_713;
const SPELL_MAGIC_GROUNDING: u32 = 19_714;
const SPELL_COUNTERSPELL: u32 = 19_715;
const SPELL_GATE_OF_SHAZZRAH: u32 = 23_138;
/// The teleport a struck player casts at Shazzrah, pulling him to them. upstream: `23139`, "effect
/// spell" of `SPELL_GATE_OF_SHAZZRAH`.
const SPELL_GATE_OF_SHAZZRAH_TELEPORT: u32 = 23_139;
/// Gate of Shazzrah's "successful teleport" signal to his AI. upstream: `AI_EVENT_CUSTOM_A`.
const SHAZZRAH_EVENT_GATE: u32 = 1;

/// Gate of Shazzrah (23138): one random player among the units the cast struck casts the teleport
/// (23139) at Shazzrah, and Shazzrah's AI is told the gate opened. The cast is a bare area
/// `SPELL_EFFECT_DUMMY`; upstream runs this once per cast (`m_scriptValue`), over the cast's whole
/// target list, which is what the on-cast hook sees.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 23138`)
pub struct GateOfShazzrah;

impl SpellScript for GateOfShazzrah {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `if (!unitTarget …) return;` — a gate that struck nothing does nothing.
        if ctx.cast_targets().is_empty() {
            return;
        }
        // "Skip Non-Players"
        let players: Vec<ObjectGuid> = ctx
            .cast_targets()
            .iter()
            .copied()
            .filter(|target| target.is_player() && ctx.unit_exists(*target))
            .collect();
        // "Cast Siphon Soul channeling spell" — the teleport, `TRIGGERED_NONE`.
        if !players.is_empty() {
            let index = rand::rng().random_range(0..players.len());
            if let Some(&player) = players.get(index) {
                ctx.creature_cast(player, caster, SPELL_GATE_OF_SHAZZRAH_TELEPORT);
            }
        }
        ctx.notify(caster, SHAZZRAH_EVENT_GATE);
    }
}

/// upstream: `boss_shazzrahAI` — Arcane Explosion, Shazzrah's Curse, Counterspell, Magic Grounding,
/// and Gate of Shazzrah (a blink to a random foe, after which he wipes his threat and casts an
/// Arcane Explosion). Standalone (`SetData`-only coupling).
#[expect(
    clippy::struct_field_names,
    reason = "each field is the timer of the spell it names, as upstream's combat actions"
)]
pub struct ShazzrahAi {
    arcane_explosion_ms: u32,
    curse_ms: u32,
    counterspell_ms: u32,
    magic_grounding_ms: u32,
    gate_ms: u32,
}

impl Default for ShazzrahAi {
    fn default() -> Self {
        ShazzrahAi {
            arcane_explosion_ms: 6_000,
            curse_ms: 10_000,
            counterspell_ms: 15_000,
            magic_grounding_ms: 24_000,
            gate_ms: 30_000,
        }
    }
}

impl CreatureScript for ShazzrahAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = ShazzrahAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_SHAZZRAH, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_SHAZZRAH, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_shazzrah.cpp` `JustReachedHome` →
    /// `SetData(TYPE_SHAZZRAH, NOT_STARTED)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_SHAZZRAH, ENCOUNTER_NOT_STARTED);
    }

    /// The gate opened: wipe the threat and blast the new spot. upstream: `boss_shazzrah.cpp`
    /// `ReceiveAIEvent(AI_EVENT_CUSTOM_A)` — `DoResetThreat()` +
    /// `DoCastSpellIfCan(nullptr, SPELL_ARCANE_EXPLOSION)`.
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == SHAZZRAH_EVENT_GATE {
            ctx.reset_threat();
            let me = ctx.me();
            ctx.cast(me, SPELL_ARCANE_EXPLOSION);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Arcane Explosion (PBAoE).
        if self.arcane_explosion_ms <= diff {
            if ctx.cast(me, SPELL_ARCANE_EXPLOSION) {
                self.arcane_explosion_ms = urand(5_000, 9_000);
            }
        } else {
            self.arcane_explosion_ms -= diff;
        }
        // Shazzrah's Curse (an AoE magic-damage-taken curse).
        if self.curse_ms <= diff {
            if ctx.cast(me, SPELL_SHAZZRAH_CURSE) {
                self.curse_ms = 20_000;
            }
        } else {
            self.curse_ms -= diff;
        }
        // Counterspell.
        if self.counterspell_ms <= diff {
            if ctx.cast(me, SPELL_COUNTERSPELL) {
                self.counterspell_ms = urand(16_000, 20_000);
            }
        } else {
            self.counterspell_ms -= diff;
        }
        // Magic Grounding (a self magic-resist buff).
        if self.magic_grounding_ms <= diff {
            if ctx.cast(me, SPELL_MAGIC_GROUNDING) {
                self.magic_grounding_ms = 35_000;
            }
        } else {
            self.magic_grounding_ms -= diff;
        }
        // Gate of Shazzrah (blink to a random foe).
        if self.gate_ms <= diff {
            if ctx.cast(me, SPELL_GATE_OF_SHAZZRAH) {
                self.gate_ms = 45_000;
            }
        } else {
            self.gate_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_golemagg` + its `TYPE_GOLEMAGG` slot.
const TYPE_GOLEMAGG: u32 = 6;
const SPELL_MAGMA_SPLASH: u32 = 13_879;
const SPELL_GOLEMAGG_DOUBLE_ATTACK: u32 = 18_943;
const SPELL_GOLEMAGG_TRUST: u32 = 20_556;
const SPELL_PYROBLAST: u32 = 20_228;
const SPELL_EARTHQUAKE: u32 = 19_798;
/// Golemagg starts Earthquakes below this health fraction. upstream: the `GetHealthPercent() >
/// 10.0f` early-out in the timerless enrage check.
const GOLEMAGG_ENRAGE_PCT: f32 = 0.10;

/// upstream: `boss_golemaggAI` — Magma Splash / Double Attack / Golemagg's Trust self-buffs on
/// reset, Pyroblast on a random foe, and Earthquakes once he drops below 10% health. Standalone
/// (`SetData`-only coupling). On death he signals his nearby [`CoreRagerAi`] adds — held alive by
/// death prevention until that moment — to end themselves.
pub struct GolemaggAi {
    pyroblast_ms: u32,
    earthquake_ms: u32,
    /// Whether Golemagg has passed 10% health and begun Earthquakes. upstream: the disabled enrage
    /// check enabling the Earthquake action.
    enraged: bool,
}

impl Default for GolemaggAi {
    fn default() -> Self {
        GolemaggAi {
            pyroblast_ms: 7_000,
            earthquake_ms: 0,
            enraged: false,
        }
    }
}

impl CreatureScript for GolemaggAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = GolemaggAi::default();
        // The self-buffs are (re)applied on reset. upstream: the Reset `CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT` casts.
        ctx.cast_with_flags(
            None,
            SPELL_MAGMA_SPLASH,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_GOLEMAGG_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_GOLEMAGG_TRUST,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GOLEMAGG, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Tell every living Core Rager within 100 yards that their master has fallen, so each drops
        // its death prevention's grip and suicides. upstream: the `GetCreatureListWithEntryInGrid`
        // + `SendAIEvent(AI_EVENT_CUSTOM_A)` loop in `JustDied`.
        for rager in ctx.creatures_near(NPC_CORE_RAGER, CORE_RAGER_GRID_RANGE) {
            ctx.notify(rager, EVENT_GOLEMAGG_DEAD);
        }
        ctx.map_set_data(TYPE_GOLEMAGG, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_golemagg.cpp` `JustReachedHome` →
    /// `SetData(TYPE_GOLEMAGG, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GOLEMAGG, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Below 10% health Golemagg starts erupting in Earthquakes.
        if !self.enraged && ctx.health_pct() <= GOLEMAGG_ENRAGE_PCT {
            self.enraged = true;
            self.earthquake_ms = 0;
        }
        // Pyroblast on a random foe.
        if self.pyroblast_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_PYROBLAST)
            {
                self.pyroblast_ms = 7_000;
            }
        } else {
            self.pyroblast_ms -= diff;
        }
        // Earthquake — only once enraged below 10%.
        if self.enraged {
            if self.earthquake_ms <= diff {
                if ctx.cast(me, SPELL_EARTHQUAKE) {
                    self.earthquake_ms = 3_000;
                }
            } else {
                self.earthquake_ms -= diff;
            }
        }
    }
}

/// upstream: `boss_golemagg`'s Core Rager constants. The dog adds (NPC 11672) flanking Golemagg.
const NPC_CORE_RAGER: u32 = 11_672;
const SPELL_THRASH: u32 = 12_787;
const SPELL_FULL_HEAL: u32 = 17_683;
const SPELL_MANGLE: u32 = 19_820;
const SPELL_QUIET_SUICIDE: u32 = 3_617;
/// The Core Rager's emote as it refuses to die and full-heals. upstream: `EMOTE_LOW_HP`.
const EMOTE_CORE_RAGER_LOW_HP: i32 = -1_409_002;
/// Below this health fraction a Core Rager full-heals itself. upstream: the `GetHealthPercent() >
/// 50.0f` early-out in the timerless heal action.
const CORE_RAGER_HEAL_PCT: f32 = 0.50;
/// How far from a dying Golemagg a Core Rager hears his death signal. upstream: the `100.0f` grid
/// search in `JustDied`.
const CORE_RAGER_GRID_RANGE: f32 = 100.0;
/// The notify code Golemagg sends his ragers on death. upstream: `AI_EVENT_CUSTOM_A` from Golemagg.
const EVENT_GOLEMAGG_DEAD: u32 = 1;

/// upstream: `mob_core_ragerAI` — Golemagg's dogs. Each keeps Thrash up, Mangles its target on a
/// timer, and full-heals below half health while bellowing it "refuses to die"; held unkillable by
/// death prevention, it only dies when Golemagg's death signal ([`EVENT_GOLEMAGG_DEAD`]) makes it
/// cast Quiet Suicide (an instakill that bypasses the death-prevention pin).
pub struct CoreRagerAi {
    mangle_ms: u32,
}

impl Default for CoreRagerAi {
    fn default() -> Self {
        CoreRagerAi { mangle_ms: 7_000 }
    }
}

impl CreatureScript for CoreRagerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = CoreRagerAi::default();
        // It cannot die while Golemagg lives, and keeps its extra-swing Thrash up. upstream: the
        // `SetDeathPrevention(true)` + the Reset `SPELL_THRASH` cast.
        ctx.set_death_prevention(true);
        ctx.cast_with_flags(
            None,
            SPELL_THRASH,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Golemagg is dead: end it. The suicide is an instakill, so it bypasses the still-set death
        // prevention. upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A)` → `SPELL_QUIET_SUICIDE`.
        if event == EVENT_GOLEMAGG_DEAD {
            ctx.cast_triggered_untargeted(SPELL_QUIET_SUICIDE);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        // Full-heal below half health (it cannot be killed first, so this stalls the fight until
        // Golemagg falls). upstream: the timerless `CORE_RAGER_HEAL` action.
        if ctx.health_pct() <= CORE_RAGER_HEAL_PCT {
            let me = ctx.me();
            if ctx.cast(me, SPELL_FULL_HEAL) {
                ctx.script_text(EMOTE_CORE_RAGER_LOW_HP, None);
            }
        }
        // Mangle the current target on a 10 s cadence (first at 7 s). upstream: `CORE_RAGER_MANGLE`.
        if self.mangle_ms <= diff {
            if ctx.cast(victim, SPELL_MANGLE) {
                self.mangle_ms = 10_000;
            }
        } else {
            self.mangle_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` / emote of `boss_garr` + its `TYPE_GARR` slot.
const TYPE_GARR: u32 = 3;
const EMOTE_MASSIVE_ERUPTION: i32 = -1_409_025;
const SPELL_ANTIMAGIC_PULSE: u32 = 19_492;
const SPELL_MAGMA_SHACKLES: u32 = 19_496;
const SPELL_GARR_ENRAGE: u32 = 19_516;
/// Cast on himself; hits the nearby Firesworn, which then erupt. upstream: `SPELL_ERUPTION_TRIGGER`.
const SPELL_ERUPTION_TRIGGER: u32 = 20_482;
const SPELL_SEPARATION_ANXIETY: u32 = 23_487;
/// A dying Firesworn casts this; it lands on Garr and enrages him. upstream: `SPELL_ENRAGE_TRIGGER`.
const SPELL_ENRAGE_TRIGGER: u32 = 19_515;

/// upstream: `boss_garrAI` — Antimagic Pulse, Magma Shackles, and a periodic Massive Eruption that
/// detonates his Firesworn; he enrages each time one of them dies (via the Enrage Trigger spell
/// landing on him). Standalone (`SetData`-only coupling); the Firesworn link rides `spell_hit`, no
/// engine event needed.
#[expect(clippy::struct_field_names)]
pub struct GarrAi {
    antimagic_pulse_ms: u32,
    magma_shackles_ms: u32,
    massive_eruption_ms: u32,
}

impl Default for GarrAi {
    fn default() -> Self {
        GarrAi {
            antimagic_pulse_ms: urand(10_000, 15_000),
            magma_shackles_ms: urand(5_000, 10_000),
            massive_eruption_ms: 6 * 60 * 1_000,
        }
    }
}

impl CreatureScript for GarrAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GarrAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GARR, ENCOUNTER_IN_PROGRESS);
        ctx.cast_with_flags(
            None,
            SPELL_SEPARATION_ANXIETY,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_GARR, ENCOUNTER_DONE);
    }

    /// A wipe releases the slot once he is home. upstream: `boss_garr.cpp` `JustReachedHome` →
    /// `SetData(TYPE_GARR, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GARR, ENCOUNTER_FAIL);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // A Firesworn's death-cry enrages Garr. upstream: `SpellHit` → `SPELL_ENRAGE`.
        if spell == SPELL_ENRAGE_TRIGGER {
            ctx.cast_triggered_untargeted(SPELL_GARR_ENRAGE);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Antimagic Pulse (dispels magic from the raid).
        if self.antimagic_pulse_ms <= diff {
            if ctx.cast(me, SPELL_ANTIMAGIC_PULSE) {
                self.antimagic_pulse_ms = urand(15_000, 20_000);
            }
        } else {
            self.antimagic_pulse_ms -= diff;
        }
        // Magma Shackles (an AoE slow).
        if self.magma_shackles_ms <= diff {
            if ctx.cast(me, SPELL_MAGMA_SHACKLES) {
                self.magma_shackles_ms = urand(10_000, 15_000);
            }
        } else {
            self.magma_shackles_ms -= diff;
        }
        // Massive Eruption — detonates the Firesworn.
        if self.massive_eruption_ms <= diff {
            if ctx.cast(me, SPELL_ERUPTION_TRIGGER) {
                ctx.script_text(EMOTE_MASSIVE_ERUPTION, None);
                self.massive_eruption_ms = 20_000;
            }
        } else {
            self.massive_eruption_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `mob_firesworn` (Garr's adds).
const SPELL_FIRESWORN_THRASH: u32 = 8_876;
const SPELL_FIRESWORN_IMMOLATE: u32 = 15_733;
const SPELL_FIRESWORN_ERUPTION: u32 = 19_497;
const SPELL_MASSIVE_ERUPTION: u32 = 20_483;

/// upstream: `mob_fireswornAI` — a Firesworn add: Thrash + Immolate self-buffs, an Eruption nova on
/// death plus an Enrage-Trigger that enrages Garr, and a Massive Eruption when Garr's trigger spell
/// hits it.
pub struct FireswornAi;

impl CreatureScript for FireswornAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.cast_with_flags(
            None,
            SPELL_FIRESWORN_THRASH,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_FIRESWORN_IMMOLATE,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, killer: ObjectGuid) {
        let me = ctx.me();
        // A slain (not self-destructed) Firesworn erupts; either way it enrages Garr.
        if killer != me {
            ctx.cast(me, SPELL_FIRESWORN_ERUPTION);
        }
        ctx.cast_triggered_untargeted(SPELL_ENRAGE_TRIGGER);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // Garr's Massive Eruption trigger detonates this Firesworn. upstream: `SpellHit`.
        if spell == SPELL_ERUPTION_TRIGGER {
            let me = ctx.me();
            ctx.cast(me, SPELL_MASSIVE_ERUPTION);
        }
    }
}

// ── instance_molten_core + the rune dousing + Majordomo Executus ─────────────────────────────────
// upstream: molten_core.cpp (`instance_molten_core`), molten_coreScripts.cpp (`go_molten_core_rune`),
// boss_majordomo_executus.cpp (`boss_majordomo`).

/// Majordomo's encounter slot. upstream: `molten_core.h` (`TYPE_MAJORDOMO`).
const TYPE_MAJORDOMO: u32 = 8;
/// Ragnaros's encounter slot. upstream: `molten_core.h` (`TYPE_RAGNAROS`).
const TYPE_RAGNAROS: u32 = 9;
/// The encounter-slot count. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 10;
/// The first and last rune-boss slots (Magmadar … Sulfuron) that gate Majordomo's summon. upstream:
/// the `for (i = TYPE_MAGMADAR; i < TYPE_MAJORDOMO; ++i)` loop in `DoSpawnMajordomoIfCan`.
const FIRST_RUNE_BOSS: u32 = TYPE_MAGMADAR;
const LAST_RUNE_BOSS: u32 = TYPE_SULFURON;

/// Majordomo Executus' creature entry. upstream: `NPC_MAJORDOMO`.
const NPC_MAJORDOMO: u32 = 12_018;
/// His fight-position summon point (the rune-event location). upstream: `m_aMajordomoLocations[0]`.
const MAJORDOMO_SUMMON: Position = Position {
    map: 409,
    zone: 0,
    x: 758.0892,
    y: -1176.712,
    z: -118.6403,
    orientation: 3.124_139,
};
/// His friendly re-summon point at Ragnaros's lair, once his encounter is DONE. upstream:
/// `m_aMajordomoLocations[1]` ("Summon and teleport location (near Ragnaros)").
const MAJORDOMO_LAIR: Position = Position {
    map: 409,
    zone: 0,
    x: 848.933,
    y: -812.875,
    z: -229.601,
    orientation: 4.046,
};
/// His arrival yell, on the initial (rune-completion) summon only. upstream: `SAY_MAJORDOMO_SPAWN`.
const SAY_MAJORDOMO_SPAWN: i32 = -1_409_004;
/// His event loot chest (his encounter awards loot via the chest, not a corpse). upstream:
/// `GO_CACHE_OF_THE_FIRE_LORD`.
const GO_CACHE_OF_THE_FIRE_LORD: u32 = 179_703;
/// The seven runes' gameobject entries, each paired with the boss slot it douses. upstream:
/// `m_aMoltenCoreRunes` (its flame-circle entries omitted — a verified data-block, no spawns).
const MOLTEN_CORE_RUNES: [(u32, u32); 7] = [
    (176_956, TYPE_MAGMADAR), // Rune of Kress
    (176_957, TYPE_GEHENNAS), // Rune of Mohn
    (176_955, TYPE_GARR),     // Rune of Blaz
    (176_953, TYPE_SHAZZRAH), // Rune of Mazj
    (176_952, TYPE_GEDDON),   // Rune of Zeth
    (176_954, TYPE_GOLEMAGG), // Rune of Theri
    (176_951, TYPE_SULFURON), // Rune of Koro
];

/// upstream: `instance_molten_core`. Tracks the ten encounter slots; once all seven rune bosses are
/// SPECIAL (their runes doused), Majordomo Executus is summoned — again on player enter after a
/// reload, friendly at Ragnaros's lair once his own encounter is DONE. (The rune flame-circle
/// removal is a verified data-block — the `GO_CIRCLE_*` objects have no spawns in classic-db.)
#[derive(Default)]
pub struct InstanceMoltenCore {
    /// The ten encounter states, indexed by `TYPE_*`. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Whether Majordomo has been summoned this session (avoids a double summon). upstream:
    /// `GetSingleCreatureFromStorage(NPC_MAJORDOMO, true)`.
    majordomo_summoned: bool,
    /// Whether the pending summon is the initial (rune-completion) one — only that arrival yells.
    /// upstream: `SpawnMajordomo`'s `initialSummon` argument (`!bByPlayerEnter`).
    initial_summon: bool,
    /// Effects queued for the map to drain after a hook.
    pending: Vec<MapEffect>,
}

impl InstanceMoltenCore {
    /// Summons Majordomo once every rune boss is SPECIAL — at the encounter spot while his fight
    /// is unfinished, else friendly at Ragnaros's lair (so a raid re-entering a Ragnaros-pending
    /// lockout can still have him summon Ragnaros). upstream: `DoSpawnMajordomoIfCan` +
    /// `SpawnMajordomo`.
    fn try_spawn_majordomo(&mut self, by_player_enter: bool) {
        // Only both events finished stop the summon for good. upstream: the
        // `TYPE_MAJORDOMO == DONE && TYPE_RAGNAROS == DONE` early-out.
        if self.get_data(TYPE_MAJORDOMO) == ENCOUNTER_DONE
            && self.get_data(TYPE_RAGNAROS) == ENCOUNTER_DONE
        {
            return;
        }
        // Already spawned this session. upstream: the alive `GetSingleCreatureFromStorage` check.
        if self.majordomo_summoned {
            return;
        }
        for slot in FIRST_RUNE_BOSS..=LAST_RUNE_BOSS {
            if self.get_data(slot) != ENCOUNTER_SPECIAL {
                return;
            }
        }
        // Encounter done → the friendly lair spawn; otherwise the fight spot. upstream:
        // `uiSummonPos = m_auiEncounter[TYPE_MAJORDOMO] == DONE ? 1 : 0`.
        let defeated = self.get_data(TYPE_MAJORDOMO) == ENCOUNTER_DONE;
        self.majordomo_summoned = true;
        self.initial_summon = !by_player_enter && !defeated;
        self.pending.push(MapEffect::SummonCreatureAt {
            entry: NPC_MAJORDOMO,
            position: if defeated {
                MAJORDOMO_LAIR
            } else {
                MAJORDOMO_SUMMON
            },
            despawn_ms: 0,
        });
    }
}

impl MapScript for InstanceMoltenCore {
    /// upstream: `instance_molten_core::IsEncounterInProgress` — any slot `IN_PROGRESS`.
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter.contains(&ENCOUNTER_IN_PROGRESS)
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
        // Majordomo defeated: (re)spawn his loot chest. upstream: `SetData(TYPE_MAJORDOMO, DONE)`
        // → `DoRespawnGameObject(GO_CACHE_OF_THE_FIRE_LORD, HOUR)`.
        if kind == TYPE_MAJORDOMO && value == ENCOUNTER_DONE {
            self.pending.push(MapEffect::RespawnGameObject {
                entry: GO_CACHE_OF_THE_FIRE_LORD,
                despawn_secs: 3_600,
            });
        }
        // Each doused rune (SPECIAL) may complete the set that summons Majordomo.
        if value == ENCOUNTER_SPECIAL {
            self.try_spawn_majordomo(false);
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn on_creature_create(&mut self, entry: u32, _guid: ObjectGuid, _position: Position) {
        // The initial (rune-completion) summon yells on arrival; a player-enter re-summon stays
        // silent. upstream: `SpawnMajordomo`'s `if (initialSummon) DoScriptText(SAY_MAJORDOMO_SPAWN)`.
        if entry == NPC_MAJORDOMO && std::mem::take(&mut self.initial_summon) {
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_MAJORDOMO,
                text_id: SAY_MAJORDOMO_SPAWN,
            });
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // Re-light a rune a previous session doused (its slot restored as SPECIAL). upstream:
        // `OnObjectCreate`'s `UseDoorOrButton` on each `GO_RUNE_*` whose slot is SPECIAL.
        if let Some(&(_, slot)) = MOLTEN_CORE_RUNES.iter().find(|&&(rune, _)| rune == entry)
            && self.get_data(slot) == ENCOUNTER_SPECIAL
        {
            self.pending.push(MapEffect::UseDoorOrButton(entry));
        }
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {
        // (Re)summon Majordomo for a raid entering with the runes doused — after a reload with
        // the set complete, or a Ragnaros-pending lockout (he returns friendly at the lair).
        // upstream: `OnPlayerEnter` → `DoSpawnMajordomoIfCan(true)`.
        self.try_spawn_majordomo(true);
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

/// Dousing a rune marks its boss's slot SPECIAL (toward summoning Majordomo). Bound per rune entry
/// with the boss slot it douses. upstream: `GOUse_go_molten_core_rune`.
pub struct GoMoltenCoreRune {
    /// The encounter slot this rune douses.
    pub boss_type: u32,
}

impl GoMoltenCoreRune {
    /// Whether the douse is accepted for the boss slot's current `state`: only a rune whose boss
    /// is dead (DONE) may be doused — a use while the boss lives, and a re-use of an already
    /// doused (SPECIAL) rune, are both swallowed. upstream: `GOUse_go_molten_core_rune`'s
    /// `GetData(m_uiType) != DONE` → `return true` reject.
    fn douse_accepted(state: u32) -> bool {
        state == ENCOUNTER_DONE
    }
}

impl GoUseScript for GoMoltenCoreRune {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if !Self::douse_accepted(ctx.map_get_data(self.boss_type)) {
            return true; // swallow the use — the rune stays unlit.
        }
        ctx.map_set_data(self.boss_type, ENCOUNTER_SPECIAL);
        false // run the default door/button behaviour (the rune lights).
    }
}

// upstream: the `boss_majordomo` `enum` (script_texts ids + spells).
const SAY_MAJORDOMO_AGGRO: i32 = -1_409_003;
const SAY_MAJORDOMO_LAST_ADD: i32 = -1_409_019;
/// His slay line (a `broadcast_text` id) and slay sound. upstream: `SAY_SLAY_1` / `SAY_SLAY_SOUND`.
const SAY_MAJORDOMO_SLAY: u32 = 9_425;
const SOUND_MAJORDOMO_SLAY: u32 = 8_036;
/// What killing a player draws from him, one at random. upstream: the constructor's
/// `AddOnKillText(SAY_SLAY_1)` + `AddOnKillSound(SAY_SLAY_SOUND)`.
const MAJORDOMO_ON_KILL: [KillReaction; 2] = [
    KillReaction::Text(SAY_MAJORDOMO_SLAY),
    KillReaction::Sound(SOUND_MAJORDOMO_SLAY),
];

/// His magic-damage and physical-damage reflection shields (one rolled each cast). upstream:
/// `SPELL_MAGIC_REFLECTION` / `SPELL_DAMAGE_REFLECTION`.
const SPELL_MAGIC_REFLECTION: u32 = 20_619;
const SPELL_DAMAGE_REFLECTION: u32 = 21_075;
/// His damage-absorb shield. upstream: `SPELL_AEGIS`.
const SPELL_AEGIS: u32 = 20_620;
/// Teleport the current victim. upstream: `SPELL_TELEPORT_TARGET`.
const SPELL_TELEPORT_TARGET: u32 = 20_534;
/// Teleport a random attacker. upstream: `SPELL_TELEPORT_RANDOM`.
const SPELL_TELEPORT_RANDOM: u32 = 20_618;
/// Cast onto the surviving Flamewaker Healers once half the adds are dead. upstream: `SPELL_IMMUNE_POLY`.
const SPELL_IMMUNE_POLY: u32 = 21_087;
/// The 100-yard leash aura keeping his Flamewaker Healers from straying. upstream: `SPELL_MAJORDOMO_SEPARATION_ANXIETY`.
const SPELL_MAJORDOMO_SEPARATION_ANXIETY: u32 = 21_094;
/// Buffs the remaining adds each time one dies. upstream: `SPELL_ENCOURAGEMENT`.
const SPELL_ENCOURAGEMENT: u32 = 21_086;
/// Buffs the last surviving add. upstream: `SPELL_CHAMPION`.
const SPELL_CHAMPION: u32 = 21_090;

/// His Flamewaker adds. upstream: `NPC_FLAMEWAKER_HEALER` / `NPC_FLAMEWAKER_ELITE`.
const NPC_FLAMEWAKER_HEALER: u32 = 11_663;
const NPC_FLAMEWAKER_ELITE: u32 = 11_664;
/// The faction he flips to when defeated (friendly). upstream: `FACTION_MAJORDOMO_FRIENDLY`.
const FACTION_MAJORDOMO_FRIENDLY: u32 = 1_080;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// The total adds guarding him. upstream: `MAX_MAJORDOMO_ADDS`.
const MAX_MAJORDOMO_ADDS: u8 = 8;
/// The regime Majordomo's eight guards are summoned under: MANUAL, i.e. the script owns their
/// removal and nothing times them out.
///
/// This was `TempSpawn::timed_ooc(0)`, on the belief that a zero despawn made a summon
/// out-of-combat *persistent*. It does the opposite. `TimedOocDespawn` is one of the regimes
/// `temp_summon_expiry` treats as timed-while-alive, so a zero lifetime hands it a deadline of
/// `Some(now)` — due on the instant — and the OOC arm of `temp_summon_tick` despawns anything not
/// currently in combat. The guards therefore appeared and were reaped on the first tick, which is
/// in-game report 85 ("the adds spawn and then disappear quickly"). `dbscript_spawn` documents the
/// identical trap for `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE`.
///
/// `ManualDespawn` is excluded from `timed_while_alive`, so its expiry is `None` and the guard
/// stands until something kills it — which is what upstream asks for.
///
/// upstream: `SpawnMajordomo`'s `SummonCreature(..., TEMPSPAWN_MANUAL_DESPAWN, DAY * IN_MILLISECONDS)`
/// (the DAY is inert under MANUAL, which despawns only on the script's say-so).
const MAJORDOMO_GUARD_SPAWN: TempSpawn = TempSpawn::manual();

/// His eight Flamewaker adds' spawn positions (4 Elite, 4 Healer). upstream: `m_aBosspawnLocs`.
const MAJORDOMO_ADDS: [(u32, f32, f32, f32, f32); MAX_MAJORDOMO_ADDS as usize] = [
    (NPC_FLAMEWAKER_ELITE, 737.945, -1156.48, -118.945, 4.468_04),
    (NPC_FLAMEWAKER_ELITE, 752.520, -1191.02, -118.218, 2.495_82),
    (NPC_FLAMEWAKER_ELITE, 752.953, -1163.94, -118.869, 3.700_10),
    (NPC_FLAMEWAKER_ELITE, 738.814, -1197.40, -118.018, 1.832_60),
    (NPC_FLAMEWAKER_HEALER, 746.939, -1194.87, -118.016, 2.216_57),
    (NPC_FLAMEWAKER_HEALER, 747.132, -1158.87, -118.897, 4.031_71),
    (NPC_FLAMEWAKER_HEALER, 757.116, -1170.12, -118.793, 3.403_39),
    (NPC_FLAMEWAKER_HEALER, 755.910, -1184.46, -118.449, 2.809_98),
];

/// His reflection-shield interval. upstream: `AddCombatAction(MAJORDOMO_REFLECTION_SHIELD, 15000u)` → 30 s.
const MAJORDOMO_REFLECTION_MS: u32 = 15_000;
const MAJORDOMO_REFLECTION_REPEAT_MS: u32 = 30_000;
/// His teleport intervals. upstream: the two teleport `AddCombatAction`s (15 s / 30 s → 25–30 s).
const MAJORDOMO_TELEPORT_RANDOM_MS: u32 = 15_000;
const MAJORDOMO_TELEPORT_TARGET_MS: u32 = 30_000;
/// His Aegis re-cast interval. upstream: `AddCombatAction(MAJORDOMO_AEGIS, 5000u)` → 25–30 s.
const MAJORDOMO_AEGIS_MS: u32 = 5_000;

// His defeat / Ragnaros-summon outro. upstream: the `HandleOutro` speech cases + the gossip enum.
const SAY_DEFEAT_1: i32 = -1_409_007;
const SAY_DEFEAT_2: i32 = -1_409_020;
const SAY_DEFEAT_3: i32 = -1_409_021;
const SAY_SUMMON_0: i32 = -1_409_023;
const SAY_SUMMON_1: i32 = -1_409_024;
const SAY_SUMMON_MAJ: i32 = -1_409_008;
const SAY_ARRIVAL1_RAG: i32 = -1_409_009;
const SAY_ARRIVAL2_MAJ: i32 = -1_409_010;
const SAY_ARRIVAL3_RAG: i32 = -1_409_011;
/// The gossip pages offered while summoning Ragnaros. upstream: `TEXT_ID_SUMMON_1`..`_3`.
const TEXT_ID_SUMMON_1: u32 = 4_995;
const TEXT_ID_SUMMON_2: u32 = 5_011;
const TEXT_ID_SUMMON_3: u32 = 5_012;
/// The option row shown on each of those pages — `gossip_texts` ids, not literals, so the wording
/// is the content database's and follows the player's locale.
/// upstream: `GOSSIP_ITEM_SUMMON_1`..`_3` in `boss_majordomo_executus.cpp`.
const GOSSIP_ITEM_SUMMON_1: i32 = -3_409_000;
const GOSSIP_ITEM_SUMMON_2: i32 = -3_409_001;
const GOSSIP_ITEM_SUMMON_3: i32 = -3_409_002;
/// Where he walks to at the lava's edge as the Ragnaros summon begins. upstream: the `case 11`
/// `MovePoint(1, 830.9636f, -814.7055f, -228.9733f)`.
const MAJORDOMO_LAVA_EDGE: (f32, f32, f32) = (830.963_6, -814.705_5, -228.973_3);
/// The lava steam vent he turns back to face. upstream: `GO_LAVA_STEAM` (`molten_core.h`).
const GO_LAVA_STEAM: u32 = 178_107;
/// A scan wide enough to reach the vent from anywhere in the lair — the stand-in for upstream's
/// instance-storage lookup (`GetSingleGameObjectFromStorage(GO_LAVA_STEAM)`).
const LAVA_STEAM_SEARCH_RANGE: f32 = 100.0;
/// His teleport-to-Ragnaros's-lair on retreat. upstream: `SPELL_TELEPORT_SELF`.
const SPELL_MAJORDOMO_TELEPORT_SELF: u32 = 19_484;
/// The Ragnaros summon channel/visual. upstream: `SPELL_SUMMON_RAGNAROS`.
const SPELL_SUMMON_RAGNAROS: u32 = 19_774;
/// `UNIT_NPC_FLAG_GOSSIP` (set when he turns friendly, so players can ask him to summon Ragnaros).
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// Ragnaros's creature entry + his summon point. upstream: `NPC_RAGNAROS`, the `case 13` summon.
const NPC_RAGNAROS: u32 = 11_502;
const RAGNAROS_SUMMON: (f32, f32, f32, f32) = (838.3082, -831.4665, -232.1853, 2.199_115);

/// upstream: `boss_majordomoAI`. He cannot be killed (death prevention); when all eight Flamewaker
/// adds die he submits — turning friendly and completing the encounter. His combat is the
/// reflection-shield / teleport / Aegis timer set. (The post-defeat retreat speech and the Ragnaros
/// gossip-summon event are sequenced with the Ragnaros port + the gossip hooks.)
#[derive(Default)]
pub struct MajordomoAi {
    /// How many Flamewaker guards have been summoned this attempt (0 = not yet summoned). The submit
    /// threshold counts against *this* — the guards actually fielded — rather than the hardcoded
    /// [`MAX_MAJORDOMO_ADDS`], so a guard that failed to summon can never make the submit
    /// unreachable. Re-armed to 0 by [`reset_state`](Self::reset_state) on a wipe, so the next pull
    /// re-summons a fresh, complete set. upstream: `m_luiMajordomoAddsGUIDs` (its `.size()`).
    adds_spawned: u8,
    /// Adds killed so far. upstream: `m_addsKilled`.
    adds_killed: u8,
    /// Whether he has submitted (so further add deaths / combat are inert). upstream:
    /// `m_bHasEncounterFinished`.
    submitted: bool,
    reflection_ms: u32,
    teleport_random_ms: u32,
    teleport_target_ms: u32,
    aegis_ms: u32,
    /// The outro speech timer (defeat retreat, then the gossip-triggered Ragnaros summon). upstream:
    /// `ResetTimer(MAJORDOMO_OUTRO, …)`.
    outro_ms: Option<u32>,
    /// The current outro speech beat. upstream: `m_speechStage`.
    speech_stage: u8,
    /// Ragnaros's guid once summoned. upstream: `m_ragnarosGuid`.
    ragnaros: Option<ObjectGuid>,
    /// The slay reaction's 10 s cooldown. It survives his resets: his `Reset` never chains to
    /// `CombatAI::Reset`, so only its own timer clears it. upstream: `CombatAI::m_onKillCooldown`.
    on_kill: OnKillReactions,
}

/// Whether a Reset must sweep Majordomo's surviving summons before re-arming the guard spawn.
///
/// `reset_state` clears `adds_spawned`, so the next `update` tick summons a fresh eight. Without a
/// sweep those land ON TOP of any guards still standing — and they are MANUAL-despawn summons by
/// necessity (a timed regime reaps them before the raid can fight them at all: report 85,
/// @ca34b50e), so nothing ever clears the pile. `adds_killed` is reset too, so the submit threshold
/// moves further out of reach on every evade rather than closer. That is in-game report 99,
/// "killing all of Majordomo's adds does not make him submit".
///
/// The exception is once he has SUBMITTED: his summon list then includes Ragnaros (the `case 13`
/// outro summon), and sweeping there would delete the boss the raid just unlocked.
///
/// Upstream never faces this at all — it summons the guard ONCE from the instance's
/// `SpawnMajordomo`, not from the boss's own update tick, so its `Reset` has nothing to re-summon
/// and only zeroes `m_addsKilled` / `m_speechStage`.
const fn reset_sweeps_summons(submitted: bool) -> bool {
    !submitted
}

/// Majordomo's reaction to one of his Flamewaker guards dying. upstream:
/// `boss_majordomoAI::SummonedCreatureJustDied`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MajordomoAddDeath {
    /// A guard fell but the fight goes on. `last_add` rallies the sole survivor (`SAY_LAST_ADD` +
    /// Champion); `immune_poly` turns the surviving healers polymorph-immune once half are dead.
    Continued { last_add: bool, immune_poly: bool },
    /// Every summoned guard is dead — Majordomo submits.
    Submitted,
}

/// Decide Majordomo's response to a guard death. `adds_killed` is the running total *after* this
/// death; `adds_total` is the number of guards actually summoned. upstream counts the submit and
/// last-add thresholds against `m_luiMajordomoAddsGUIDs.size()` (not the hardcoded
/// [`MAX_MAJORDOMO_ADDS`]), so a guard that failed to summon can never make the submit unreachable;
/// the half-adds polymorph-immunity gate keeps upstream's literal `MAX_MAJORDOMO_ADDS / 2`.
/// Combat-pure so it can be tested without a live map. upstream: `SummonedCreatureJustDied`.
fn majordomo_add_death(adds_killed: u8, adds_total: u8) -> MajordomoAddDeath {
    // All summoned guards dead → submit (upstream's `== size()` branch; `>=` is defensive).
    if adds_killed >= adds_total {
        return MajordomoAddDeath::Submitted;
    }
    MajordomoAddDeath::Continued {
        last_add: adds_killed == adds_total.saturating_sub(1),
        immune_poly: adds_killed >= MAX_MAJORDOMO_ADDS / 2,
    }
}

impl MajordomoAi {
    /// Resets all per-attempt state — counters, the guard latch, combat timers, and the outro
    /// machine — so a re-pull after a wipe is winnable again. Crucially it clears `adds_spawned` to
    /// 0 so [`update`](Self::update) re-summons a fresh, complete guard; upstream's `Reset` only
    /// zeroes `m_addsKilled`/`m_speechStage` and never clears the guid list, so a partial-kill wipe
    /// there can never re-reach the submit threshold. Combat-pure so the reset can be tested without
    /// a live map. upstream: `boss_majordomoAI::Reset` (hardened per bug #57).
    fn reset_state(&mut self) {
        self.adds_spawned = 0;
        self.adds_killed = 0;
        self.submitted = false;
        self.reflection_ms = MAJORDOMO_REFLECTION_MS;
        self.teleport_random_ms = MAJORDOMO_TELEPORT_RANDOM_MS;
        self.teleport_target_ms = MAJORDOMO_TELEPORT_TARGET_MS;
        self.aegis_ms = MAJORDOMO_AEGIS_MS;
        self.outro_ms = None;
        self.speech_stage = 0;
        self.ragnaros = None;
    }

    fn submit(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.submitted = true;
        ctx.map_set_data(TYPE_MAJORDOMO, ENCOUNTER_DONE);
        // Turn friendly, stop fighting, open his gossip, and start his defeat speech. upstream:
        // `JustReachedHome` (encounter finished) → friendly + gossip + `m_speechStage = 1`.
        let me = ctx.me();
        ctx.set_creature_faction_temporary(
            me,
            FACTION_MAJORDOMO_FRIENDLY,
            TEMPFACTION_RESTORE_RESPAWN,
        );
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_combat_script(true);
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
        self.speech_stage = 1;
        self.outro_ms = Some(0);
    }

    /// Drives the outro speech beats, returning the delay to the next beat (`None` = done).
    /// upstream: `boss_majordomoAI::HandleOutro`.
    fn handle_outro(&mut self, ctx: &mut ScriptCtx<'_>) -> Option<u32> {
        let me = ctx.me();
        match self.speech_stage {
            // Defeat retreat.
            1 => {
                ctx.script_text(SAY_DEFEAT_1, None);
                self.speech_stage = 2;
                Some(7_500)
            }
            2 => {
                ctx.script_text(SAY_DEFEAT_2, None);
                self.speech_stage = 3;
                Some(8_000)
            }
            3 => {
                ctx.script_text(SAY_DEFEAT_3, None);
                self.speech_stage = 4;
                Some(21_500)
            }
            4 => {
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_TELEPORT_SELF)` — untriggered.
                ctx.cast_with_flags(Some(me), SPELL_MAJORDOMO_TELEPORT_SELF, 0);
                self.speech_stage = 5;
                Some(900)
            }
            5 => {
                ctx.despawn_summons(); // his now-dead Flamewaker adds
                self.speech_stage = 0;
                None
            }
            // Ragnaros summon (gossip-triggered).
            10 => {
                ctx.script_text(SAY_SUMMON_1, None);
                self.speech_stage = 11;
                Some(1_000)
            }
            11 => {
                // upstream: `DoCastSpellIfCan(nullptr, SPELL_SUMMON_RAGNAROS)` — untriggered.
                ctx.cast_with_flags(None, SPELL_SUMMON_RAGNAROS, 0);
                // He walks out toward the lava as the summon begins. upstream: `case 11`'s
                // `MovePoint(1, …)` right after the summon cast.
                let (x, y, z) = MAJORDOMO_LAVA_EDGE;
                ctx.move_to_point(x, y, z, 1);
                self.speech_stage = 12;
                Some(11_500)
            }
            12 => {
                // Turn back to the steam vent. upstream: `case 12`'s
                // `SetFacingToObject(GO_LAVA_STEAM)`.
                if let Some(steam) =
                    ctx.nearest_gameobject_guid(GO_LAVA_STEAM, LAVA_STEAM_SEARCH_RANGE)
                {
                    ctx.face_object(steam);
                }
                ctx.script_text(SAY_SUMMON_MAJ, None);
                self.speech_stage = 13;
                Some(8_000)
            }
            13 => {
                // Summon Ragnaros (immune until his own arrival). upstream: `case 13` SummonCreature.
                let (x, y, z, o) = RAGNAROS_SUMMON;
                self.ragnaros = Some(ctx.summon_at(
                    NPC_RAGNAROS,
                    (x, y, z, o),
                    TempSpawn::manual(),
                    None,
                    None,
                ));
                self.speech_stage = 14;
                Some(8_700)
            }
            14 => {
                ctx.script_text_by_entry(NPC_RAGNAROS, SAY_ARRIVAL1_RAG);
                self.speech_stage = 15;
                Some(11_700)
            }
            15 => {
                ctx.script_text(SAY_ARRIVAL2_MAJ, None);
                self.speech_stage = 16;
                Some(8_700)
            }
            16 => {
                ctx.script_text_by_entry(NPC_RAGNAROS, SAY_ARRIVAL3_RAG);
                self.speech_stage = 17;
                Some(16_500)
            }
            17 => {
                // Ragnaros incinerates Majordomo — the hit arms Ragnaros's arrival. upstream:
                // `ragnaros->CastSpell(majordomo, SPELL_ELEMENTAL_FIRE)`.
                if let Some(ragnaros) = self.ragnaros {
                    ctx.creature_cast(ragnaros, me, SPELL_ELEMENTAL_FIRE_KILL);
                }
                self.speech_stage = 0;
                None
            }
            _ => None,
        }
    }
}

impl CreatureScript for MajordomoAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Sweep guards still standing from the previous attempt BEFORE re-arming the summon; see
        // [`reset_sweeps_summons`] for why, and for why a submitted Majordomo is exempt.
        if reset_sweeps_summons(self.submitted) {
            ctx.despawn_summons();
        }
        self.reset_state();
        ctx.set_combat_script(false);
        ctx.set_death_prevention(true);
        // A post-defeat re-summon (his slot already DONE — the lair spawn): friendly,
        // untouchable, gossip open so the raid can still ask for Ragnaros; no guard adds.
        // upstream: `SpawnMajordomo`'s `summonPos == 1` arm (FACTION_MAJORDOMO_FRIENDLY +
        // UNIT_FLAG_IMMUNE_TO_PLAYER + UNIT_NPC_FLAG_GOSSIP, no `m_aBosspawnLocs` loop).
        // Otherwise (a hostile fight-spot spawn) the guard of eight Flamewakers is summoned from the
        // first `update` tick, not here — see the add-spawn block in [`update`](Self::update).
        // Summoning them at Reset/spawn time (nested inside Majordomo's own placement) did not
        // reliably place them, so nothing guarded the room.
        if ctx.map_get_data(TYPE_MAJORDOMO) == ENCOUNTER_DONE {
            let me = ctx.me();
            ctx.set_creature_faction_temporary(
                me,
                FACTION_MAJORDOMO_FRIENDLY,
                TEMPFACTION_RESTORE_RESPAWN,
            );
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
            ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
        } else {
            // A hostile (fight-spot) spawn, or a mid-fight wipe: clear any Flamewaker guards left
            // over from a partial-kill attempt so the first `update` tick re-arms a fresh, complete
            // set of eight. Without this the re-summon (`adds_spawned` re-armed to 0) would stack a
            // second guard on top of the survivors — the zero-despawn guards are OOC-persistent and
            // are *not* removed on evade. In the hostile state Ragnaros has never been summoned (that
            // only happens post-submit), so this despawns Flamewakers only. upstream (bug #57):
            // molten_core.cpp `SpawnMajordomo`'s guard loop + `boss_majordomo_executus.cpp` `Reset`.
            ctx.despawn_summons();
        }
    }

    /// A wipe FAILs the encounter once he is home — unless he already submitted (his slot is DONE,
    /// and the defeated Majordomo's own outro owns him from there). The slot, not `submitted`, is
    /// the test: `reset_state` clears `submitted` on every Reset, and the evade's Reset runs before
    /// the walk home. upstream: `boss_majordomo_executus.cpp` `JustReachedHome`'s
    /// `if (!m_bHasEncounterFinished) SetData(TYPE_MAJORDOMO, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        if ctx.map_get_data(TYPE_MAJORDOMO) != ENCOUNTER_DONE {
            ctx.map_set_data(TYPE_MAJORDOMO, ENCOUNTER_FAIL);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_MAJORDOMO_AGGRO, None);
        ctx.cast_with_flags(
            None,
            SPELL_MAJORDOMO_SEPARATION_ANXIETY,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_AEGIS,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.map_set_data(TYPE_MAJORDOMO, ENCOUNTER_IN_PROGRESS);
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry != NPC_FLAMEWAKER_HEALER && entry != NPC_FLAMEWAKER_ELITE {
            return;
        }
        self.adds_killed += 1;
        let me = ctx.me();
        // Count against the guards actually summoned, not the hardcoded eight, so a guard that
        // failed to summon never makes the submit unreachable. upstream: `SummonedCreatureJustDied`
        // compares against `m_luiMajordomoAddsGUIDs.size()`.
        match majordomo_add_death(self.adds_killed, self.adds_spawned) {
            MajordomoAddDeath::Submitted => {
                // All adds dead: he submits. upstream: m_bHasEncounterFinished + MoveTargetedHome.
                self.submit(ctx);
            }
            MajordomoAddDeath::Continued {
                last_add,
                immune_poly,
            } => {
                if last_add {
                    // One add left: rally it. upstream: SAY_LAST_ADD + SPELL_CHAMPION.
                    ctx.script_text(SAY_MAJORDOMO_LAST_ADD, None);
                    ctx.cast(me, SPELL_CHAMPION);
                }
                // Half the adds dead: the surviving healers become polymorph-immune.
                if immune_poly {
                    ctx.cast(me, SPELL_IMMUNE_POLY);
                }
                ctx.cast(me, SPELL_ENCOURAGEMENT);
            }
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // Offer to summon Ragnaros while that encounter is not yet underway. upstream:
        // `GossipHello_boss_majordomo` (RAGNAROS NOT_STARTED / FAIL).
        let ragnaros_state = ctx.map_get_data(TYPE_RAGNAROS);
        if ragnaros_state == ENCOUNTER_NOT_STARTED || ragnaros_state == ENCOUNTER_FAIL {
            ctx.send_gossip_menu_ids(
                player,
                TEXT_ID_SUMMON_1,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_SUMMON_1,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
        }
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // Walk the three confirmation pages, then start the summon — each page named by the action
        // of the row that opens it. upstream: `GossipSelect_boss_majordomo`.
        if action == gossip_action::INFO_DEF + 1 {
            ctx.send_gossip_menu_ids(
                player,
                TEXT_ID_SUMMON_2,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_SUMMON_2,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 2,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 2 {
            ctx.send_gossip_menu_ids(
                player,
                TEXT_ID_SUMMON_3,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_SUMMON_3,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 3,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 3 {
            ctx.close_gossip(player);
            // Start the Ragnaros summon event (once). upstream: `StartSummonEvent`.
            if self.ragnaros.is_none() {
                ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
                ctx.script_text(SAY_SUMMON_0, Some(player));
                self.speech_stage = 10;
                self.outro_ms = Some(5_000);
            }
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &MAJORDOMO_ON_KILL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Ragnaros emerges from the lava as he is summoned. upstream: `JustSummoned(NPC_RAGNAROS)`.
        if entry == NPC_RAGNAROS {
            self.ragnaros = Some(summon);
            ctx.creature_cast(summon, summon, SPELL_RAGNA_EMERGE);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // Summon his guard of eight Flamewakers on the first tick after a hostile spawn. Summoning
        // them from reset() — nested inside Majordomo's own placement — did not reliably put them in
        // the room; vmangos spawns the guard from UpdateAI, which this mirrors. Skipped for the
        // friendly post-defeat re-summon (TYPE_MAJORDOMO == DONE brings no guard). upstream (vmangos):
        // `boss_majordomo_executus` UpdateAI's `!AddSpawn` guard.
        if self.adds_spawned == 0 && ctx.map_get_data(TYPE_MAJORDOMO) != ENCOUNTER_DONE {
            for &(entry, x, y, z, o) in &MAJORDOMO_ADDS {
                ctx.summon_at(entry, (x, y, z, o), MAJORDOMO_GUARD_SPAWN, None, None);
                // Track the guard actually fielded; the submit threshold counts against this.
                // upstream: `JustSummoned` pushing each add into `m_luiMajordomoAddsGUIDs`.
                self.adds_spawned += 1;
            }
        }
        // The outro speech machine runs regardless of combat (defeat retreat + Ragnaros summon).
        if let Some(remaining) = self.outro_ms {
            if remaining <= diff {
                self.outro_ms = self.handle_outro(ctx);
            } else {
                self.outro_ms = Some(remaining - diff);
            }
        }
        if self.submitted || ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.reflection_ms <= diff {
            let shield = if rand::random::<bool>() {
                SPELL_DAMAGE_REFLECTION
            } else {
                SPELL_MAGIC_REFLECTION
            };
            if ctx.cast(me, shield) {
                self.reflection_ms = MAJORDOMO_REFLECTION_REPEAT_MS;
            }
        } else {
            self.reflection_ms -= diff;
        }
        if self.teleport_random_ms <= diff {
            // upstream: the RANDOM action teleports the current victim, then wipes threat.
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_TELEPORT_TARGET)
            {
                ctx.reset_threat();
                self.teleport_random_ms = urand(25_000, 30_000);
            }
        } else {
            self.teleport_random_ms -= diff;
        }
        if self.teleport_target_ms <= diff {
            // upstream: the TARGET action teleports a random attacker, then wipes threat.
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_TELEPORT_RANDOM)
            {
                ctx.reset_threat();
                self.teleport_target_ms = urand(25_000, 30_000);
            }
        } else {
            self.teleport_target_ms -= diff;
        }
        if self.aegis_ms <= diff {
            if ctx.cast(me, SPELL_AEGIS) {
                self.aegis_ms = urand(25_000, 30_000);
            }
        } else {
            self.aegis_ms -= diff;
        }
    }
}

// ── Ragnaros ────────────────────────────────────────────────────────────────────────────────────
// upstream: boss_ragnaros.cpp (`boss_ragnaros`).

// upstream: the `boss_ragnaros` `enum` (script_texts ids + spells).
const SAY_RAGNAROS_ARRIVAL: i32 = -1_409_012;
const SAY_REINFORCEMENTS_1: i32 = -1_409_013;
const SAY_REINFORCEMENTS_2: i32 = -1_409_014;
const SAY_HAMMER: i32 = -1_409_015;
const SAY_WRATH: i32 = -1_409_016;
/// His slay line (a `broadcast_text` id). upstream: `SAY_KILL`.
const SAY_RAGNAROS_KILL: u32 = 7_626;
/// `AddOnKillText(SAY_KILL)`.
const RAGNAROS_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_RAGNAROS_KILL)];

/// His threat-wiping area strike. upstream: `SPELL_WRATH_OF_RAGNAROS`.
const SPELL_WRATH_OF_RAGNAROS: u32 = 20_566;
/// His melee fire-proc self-aura. upstream: `SPELL_ELEMENTAL_FIRE`.
const SPELL_ELEMENTAL_FIRE: u32 = 20_563;
/// His ranged attack when no one is in melee. upstream: `SPELL_MAGMA_BLAST`.
const SPELL_MAGMA_BLAST: u32 = 20_565;
/// A self-buff applied on reset. upstream: `SPELL_MELT_WEAPON`.
const SPELL_MELT_WEAPON: u32 = 21_387;
/// The stealth aura held while submerged. upstream: `SPELL_RAGNA_SUBMERGE`.
const SPELL_RAGNA_SUBMERGE: u32 = 21_107;
/// The submerge-into-lava visual. upstream: `SPELL_RAGNA_SUBMERGE_VISUAL`.
const SPELL_RAGNA_SUBMERGE_VISUAL: u32 = 20_567;
/// The emerge-from-lava cast. upstream: `SPELL_RAGNA_EMERGE`.
const SPELL_RAGNA_EMERGE: u32 = 20_568;
/// Makes him immune + passive while submerged. upstream: `SPELL_SUBMERGE_EFFECT`.
const SPELL_SUBMERGE_EFFECT: u32 = 21_859;
/// The Elemental Fire he casts on Majordomo to kill him on arrival. upstream: `SPELL_ELEMENTAL_FIRE_KILL`.
const SPELL_ELEMENTAL_FIRE_KILL: u32 = 19_773;
/// A hammer hurled at a random mana-user. upstream: `SPELL_MIGHT_OF_RAGNAROS`.
const SPELL_MIGHT_OF_RAGNAROS: u32 = 21_154;
/// His randomly-placed lava eruptions. upstream: `SPELL_LAVA_BURST`.
const SPELL_LAVA_BURST: u32 = 21_908;
/// The Sons of Flame's self-buffs. upstream: `SPELL_DOUBLE_ATTACK` / `SPELL_LAVA_SHIELD`.
const SPELL_SON_DOUBLE_ATTACK: u32 = 19_818;
const SPELL_LAVA_SHIELD: u32 = 21_857;

/// His add summoned while submerged. upstream: `NPC_SON_OF_FLAME`.
const NPC_SON_OF_FLAME: u32 = 12_143;
/// How many Sons of Flame he summons. upstream: `NB_ADDS_IN_SUBMERGE`.
const NB_SONS_OF_FLAME: u32 = 8;

/// `UNIT_FLAG_UNINTERACTIBLE` (untargetable while submerged). upstream: Unit.h.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER` (dropped on arrival). upstream: Unit.h.
const UNIT_FLAG_RAGNAROS_IMMUNE: u32 = 0x0000_0100;
/// `EMOTE_STATE_STAND`. upstream: SharedDefines.h.
const EMOTE_STATE_STAND: u32 = 26;

/// His phase-cycle interval (3 minutes emerged → submerge). upstream: `3 * MINUTE`.
const RAGNAROS_PHASE_MS: u32 = 3 * 60 * 1_000;
/// How long he stays submerged. upstream: the SUBMERGED `90 * IN_MILLISECONDS`.
const RAGNAROS_SUBMERGED_MS: u32 = 90_000;
/// The radius the Sons of Flame ring him at. (Upstream's eight summon spells place them at fixed
/// offsets; their exact spots are cosmetic — a ring around Ragnaros is faithful.)
const SONS_RING_RADIUS: f32 = 20.0;

/// Ragnaros's phase. upstream: `PHASE_EMERGING`/`PHASE_EMERGED`/`PHASE_SUBMERGING`/`PHASE_SUBMERGED`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum RagnarosPhase {
    Emerging,
    #[default]
    Emerged,
    Submerging,
    Submerged,
}

/// upstream: `boss_ragnarosAI`. A stationary fire lord who cycles emerged combat (Wrath / Might /
/// Magma Blast / Lava Burst) with a submerge phase that spawns eight Sons of Flame; he re-emerges
/// when they die or after 90 s. He is summoned (immune) by Majordomo's outro — his arrival sequence
/// (`enter_combat`) fires once Majordomo's death-cast lands; that gossip-summon outro is the paired
/// next unit, so this boss waits in its immune spawn state until it lands.
pub struct RagnarosAi {
    phase: RagnarosPhase,
    add_count: u32,
    submerged_once: bool,
    aggro_yelled: bool,
    /// Tracks consecutive ticks with no melee target, to start Magma Blast. upstream: `m_rangeCheckState`.
    range_check_state: i32,
    phase_ms: u32,
    wrath_ms: u32,
    might_ms: u32,
    magma_ms: u32,
    lava_ms: u32,
    /// The post-summon arrival sequence. upstream: `RAGNAROS_ENTER_COMBAT`.
    enter_combat_ms: Option<u32>,
    /// The slay reaction's 10 s cooldown (his `Reset` chains to `CombatAI::Reset`, which clears
    /// it). upstream: `AddOnKillText(SAY_KILL)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for RagnarosAi {
    fn default() -> Self {
        RagnarosAi {
            phase: RagnarosPhase::Emerged,
            add_count: 0,
            submerged_once: false,
            aggro_yelled: false,
            range_check_state: -1,
            phase_ms: RAGNAROS_PHASE_MS,
            wrath_ms: 30_000,
            might_ms: 11_000,
            magma_ms: 2_000,
            lava_ms: 20_000,
            enter_combat_ms: None,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl RagnarosAi {
    /// Submerge → spawn Sons → re-emerge, advancing one step each phase-timer fire. upstream:
    /// `boss_ragnarosAI::HandlePhaseTransition`.
    #[expect(
        clippy::cast_precision_loss,
        reason = "the ring index/count are 0..8 — exact as f32"
    )]
    fn handle_phase_transition(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        match self.phase {
            RagnarosPhase::Emerged => {
                ctx.cast_triggered_at_self(SPELL_RAGNA_SUBMERGE_VISUAL);
                ctx.cast_triggered_untargeted(SPELL_SUBMERGE_EFFECT);
                ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
                ctx.script_text(
                    if self.submerged_once {
                        SAY_REINFORCEMENTS_2
                    } else {
                        SAY_REINFORCEMENTS_1
                    },
                    None,
                );
                self.submerged_once = true;
                // Summon eight Sons of Flame in a ring. upstream: SPELL_SUMMON_SONS_FLAME (a dummy
                // triggering eight summon spells at fixed offsets).
                if let Some((x, y, z, _)) = ctx.unit_position(me) {
                    for i in 0..NB_SONS_OF_FLAME {
                        let angle = std::f32::consts::TAU * (i as f32) / (NB_SONS_OF_FLAME as f32);
                        let sx = angle.cos().mul_add(SONS_RING_RADIUS, x);
                        let sy = angle.sin().mul_add(SONS_RING_RADIUS, y);
                        ctx.summon_at(
                            NPC_SON_OF_FLAME,
                            (sx, sy, z, angle),
                            TempSpawn::manual(),
                            None,
                            None,
                        );
                    }
                    self.add_count = NB_SONS_OF_FLAME;
                }
                ctx.set_melee_enabled(false);
                self.phase = RagnarosPhase::Submerging;
                self.phase_ms = 3_000;
            }
            RagnarosPhase::Submerging => {
                ctx.cast_triggered_untargeted(SPELL_RAGNA_SUBMERGE);
                self.phase = RagnarosPhase::Submerged;
                self.phase_ms = RAGNAROS_SUBMERGED_MS;
            }
            RagnarosPhase::Submerged => {
                ctx.remove_aura(SPELL_RAGNA_SUBMERGE);
                ctx.remove_aura(SPELL_SUBMERGE_EFFECT);
                ctx.remove_aura(SPELL_RAGNA_SUBMERGE_VISUAL);
                self.phase = RagnarosPhase::Emerging;
                self.phase_ms = 500;
            }
            RagnarosPhase::Emerging => {
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_RAGNA_EMERGE)` — untriggered.
                ctx.cast_with_flags(Some(me), SPELL_RAGNA_EMERGE, 0);
                ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
                ctx.set_melee_enabled(true);
                self.phase = RagnarosPhase::Emerged;
                self.phase_ms = RAGNAROS_PHASE_MS;
                self.wrath_ms = 20_000;
                self.might_ms = urand(11_000, 30_000);
                self.magma_ms = 3_000;
                self.lava_ms = urand(5_000, 25_000);
            }
        }
    }
}

impl CreatureScript for RagnarosAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = RagnarosAi::default();
        // Stationary fire lord: no chase, standing emote, submerge auras cleared, self-buffs on.
        ctx.set_combat_movement(false);
        ctx.set_emote_state(EMOTE_STATE_STAND);
        ctx.remove_aura(SPELL_RAGNA_SUBMERGE);
        ctx.remove_aura(SPELL_SUBMERGE_EFFECT);
        ctx.cast_with_flags(
            None,
            SPELL_MELT_WEAPON,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_ELEMENTAL_FIRE,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.despawn_summons();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_RAGNAROS, ENCOUNTER_IN_PROGRESS);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &RAGNAROS_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_RAGNAROS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_RAGNAROS, ENCOUNTER_FAIL);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // Arrival: when his Elemental Fire kills Majordomo (cast from Majordomo's outro), arm the
        // enter-combat sequence. upstream: SpellHitTarget(SPELL_ELEMENTAL_FIRE_KILL on NPC_MAJORDOMO).
        if spell == SPELL_ELEMENTAL_FIRE_KILL && target.entry() == NPC_MAJORDOMO {
            self.enter_combat_ms = Some(10_000);
        } else if spell == SPELL_WRATH_OF_RAGNAROS {
            ctx.modify_threat_pct(target, -100);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_SON_OF_FLAME {
            // upstream: `summoned->AI()->DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK /
            // SPELL_LAVA_SHIELD, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)` (boss_ragnaros.cpp:173-174).
            let flags = cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT;
            ctx.creature_cast_with_flags(summon, None, SPELL_SON_DOUBLE_ATTACK, flags);
            ctx.creature_cast_with_flags(summon, None, SPELL_LAVA_SHIELD, flags);
            if let Some(victim) = ctx.victim() {
                ctx.start_attack(summon, victim);
            }
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // When every Son of Flame is dead, re-emerge soon. upstream: SummonedCreatureJustDied.
        if entry == NPC_SON_OF_FLAME {
            self.add_count = self.add_count.saturating_sub(1);
            if self.add_count == 0 && self.phase == RagnarosPhase::Submerged {
                self.phase_ms = self.phase_ms.min(1_000);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The post-summon arrival sequence runs before combat. upstream: HandleEnterCombat.
        if let Some(remaining) = self.enter_combat_ms {
            if remaining <= diff {
                self.enter_combat_ms = None;
                if self.aggro_yelled {
                    let me = ctx.me();
                    ctx.set_unit_flag(UNIT_FLAG_RAGNAROS_IMMUNE, false);
                    ctx.set_in_combat_with_zone();
                    let _ = me;
                } else {
                    self.aggro_yelled = true;
                    ctx.script_text(SAY_RAGNAROS_ARRIVAL, None);
                    self.enter_combat_ms = Some(3_000);
                }
            } else {
                self.enter_combat_ms = Some(remaining - diff);
            }
        }

        // The phase cycle runs whenever he is engaged.
        if ctx.victim().is_none() {
            return;
        }
        if self.phase_ms <= diff {
            self.handle_phase_transition(ctx);
        } else {
            self.phase_ms -= diff;
        }

        // Emerged-phase abilities only.
        if self.phase != RagnarosPhase::Emerged {
            return;
        }
        let me = ctx.me();
        if self.wrath_ms <= diff {
            if ctx.cast(me, SPELL_WRATH_OF_RAGNAROS) {
                ctx.script_text(SAY_WRATH, None);
                self.wrath_ms = 25_000;
            }
        } else {
            self.wrath_ms -= diff;
        }
        if self.might_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_MIGHT_OF_RAGNAROS)
            {
                ctx.script_text(SAY_HAMMER, None);
                self.might_ms = urand(11_000, 30_000);
            }
        } else {
            self.might_ms -= diff;
        }
        if self.magma_ms <= diff {
            // Magma Blast spams a random player only while no one is in melee range. upstream: the
            // `m_rangeCheckState` gate (two consecutive out-of-melee ticks).
            let in_melee = ctx
                .victim()
                .is_some_and(|victim| ctx.can_reach_melee(victim));
            let mut timer = 500;
            if in_melee {
                self.range_check_state = -1;
            } else {
                self.range_check_state += 1;
                if self.range_check_state > 1
                    && let Some(target) = ctx.random_attacker()
                    && ctx.cast(target, SPELL_MAGMA_BLAST)
                {
                    timer = 2_500;
                }
            }
            self.magma_ms = timer;
        } else {
            self.magma_ms -= diff;
        }
        if self.lava_ms <= diff {
            if ctx.cast(me, SPELL_LAVA_BURST) {
                self.lava_ms = urand(5_000, 25_000);
            }
        } else {
            self.lava_ms -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use world_core::scripts::ENCOUNTER_SPECIAL;
    use world_core::world::TempSpawnType;

    #[test]
    fn majordomo_summons_only_after_all_seven_runes_are_doused() {
        // Arrange
        let mut mc = InstanceMoltenCore::default();

        // Act / Assert — the first six doused runes summon nothing.
        for slot in FIRST_RUNE_BOSS..LAST_RUNE_BOSS {
            mc.set_data(slot, ENCOUNTER_SPECIAL);
        }
        assert!(
            mc.take_effects().is_empty(),
            "Majordomo stays away while any rune is undoused"
        );

        // Act / Assert — dousing the seventh summons Majordomo.
        mc.set_data(LAST_RUNE_BOSS, ENCOUNTER_SPECIAL);
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::SummonCreatureAt {
                entry: NPC_MAJORDOMO,
                position: MAJORDOMO_SUMMON,
                despawn_ms: 0,
            }],
            "all seven doused runes summon Majordomo Executus"
        );
    }

    #[test]
    fn majordomo_is_summoned_only_once() {
        // Arrange — all seven runes doused (Majordomo summoned).
        let mut mc = InstanceMoltenCore::default();
        for slot in FIRST_RUNE_BOSS..=LAST_RUNE_BOSS {
            mc.set_data(slot, ENCOUNTER_SPECIAL);
        }
        let _ = mc.take_effects();

        // Act — re-dousing a rune must not summon a second Majordomo.
        mc.set_data(FIRST_RUNE_BOSS, ENCOUNTER_SPECIAL);

        // Assert
        assert!(mc.take_effects().is_empty());
    }

    /// The slots of a save with all seven runes doused and the given Majordomo/Ragnaros states.
    fn doused_slots(majordomo: u32, ragnaros: u32) -> [u32; MAX_ENCOUNTER] {
        [
            ENCOUNTER_DONE, // Lucifron (rune-less)
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_SPECIAL,
            majordomo,
            ragnaros,
        ]
    }

    #[test]
    fn rune_douse_is_rejected_unless_its_boss_is_done() {
        // Arrange / Act / Assert — a live, mid-fight, wiped, or already-doused boss slot all
        // reject the use. upstream: `GOUse_go_molten_core_rune`'s `!= DONE` early-return.
        for state in [
            ENCOUNTER_NOT_STARTED,
            ENCOUNTER_IN_PROGRESS,
            ENCOUNTER_FAIL,
            ENCOUNTER_SPECIAL,
        ] {
            assert!(
                !GoMoltenCoreRune::douse_accepted(state),
                "boss state {state} must reject the douse"
            );
        }
        assert!(
            GoMoltenCoreRune::douse_accepted(ENCOUNTER_DONE),
            "a dead boss's rune accepts the douse"
        );
    }

    #[test]
    fn majordomo_done_respawns_the_cache_of_the_firelord() {
        // Arrange
        let mut mc = InstanceMoltenCore::default();

        // Act — Majordomo submits (his slot goes DONE).
        mc.set_data(TYPE_MAJORDOMO, ENCOUNTER_DONE);

        // Assert
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::RespawnGameObject {
                entry: GO_CACHE_OF_THE_FIRE_LORD,
                despawn_secs: 3_600,
            }],
            "Majordomo's defeat spawns his loot chest for an hour"
        );
    }

    #[test]
    fn restored_doused_runes_resummon_majordomo_on_player_enter() {
        // Arrange — a reload with all seven runes doused, Majordomo unkilled.
        let mut mc = InstanceMoltenCore::default();
        mc.restore_state(&doused_slots(ENCOUNTER_NOT_STARTED, ENCOUNTER_NOT_STARTED));
        assert!(
            mc.take_effects().is_empty(),
            "the restore alone spawns nothing"
        );

        // Act
        mc.on_player_enter(ObjectGuid::EMPTY, &|_| 0);

        // Assert — he returns at the fight spot.
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::SummonCreatureAt {
                entry: NPC_MAJORDOMO,
                position: MAJORDOMO_SUMMON,
                despawn_ms: 0,
            }],
            "a player entering with the runes doused re-summons Majordomo"
        );
    }

    #[test]
    fn defeated_majordomo_returns_friendly_at_ragnaros_lair_on_player_enter() {
        // Arrange — a reload after Majordomo's defeat, Ragnaros unkilled.
        let mut mc = InstanceMoltenCore::default();
        mc.restore_state(&doused_slots(ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED));

        // Act
        mc.on_player_enter(ObjectGuid::EMPTY, &|_| 0);

        // Assert — he returns at Ragnaros's lair (the friendly gossip spawn).
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::SummonCreatureAt {
                entry: NPC_MAJORDOMO,
                position: MAJORDOMO_LAIR,
                despawn_ms: 0,
            }],
            "a Ragnaros-pending lockout re-summons Majordomo at the lair"
        );
    }

    #[test]
    fn no_resummon_once_majordomo_and_ragnaros_are_both_done() {
        // Arrange — a cleared instance.
        let mut mc = InstanceMoltenCore::default();
        mc.restore_state(&doused_slots(ENCOUNTER_DONE, ENCOUNTER_DONE));

        // Act
        mc.on_player_enter(ObjectGuid::EMPTY, &|_| 0);

        // Assert
        assert!(
            mc.take_effects().is_empty(),
            "both events done: Majordomo stays gone"
        );
    }

    #[test]
    fn player_enter_with_undoused_runes_summons_nothing() {
        // Arrange — a fresh instance.
        let mut mc = InstanceMoltenCore::default();

        // Act
        mc.on_player_enter(ObjectGuid::EMPTY, &|_| 0);

        // Assert
        assert!(mc.take_effects().is_empty());
    }

    #[test]
    fn initial_summon_yells_on_arrival() {
        // Arrange — the initial summon: all runes doused live.
        let mut mc = InstanceMoltenCore::default();
        for slot in FIRST_RUNE_BOSS..=LAST_RUNE_BOSS {
            mc.set_data(slot, ENCOUNTER_SPECIAL);
        }
        let _ = mc.take_effects();

        // Act — Majordomo arrives on the map.
        mc.on_creature_create(NPC_MAJORDOMO, ObjectGuid::EMPTY, MAJORDOMO_SUMMON);

        // Assert
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::MonsterScriptText {
                entry: NPC_MAJORDOMO,
                text_id: SAY_MAJORDOMO_SPAWN,
            }],
            "the rune-completion summon yells once"
        );
    }

    #[test]
    fn player_enter_resummon_does_not_yell() {
        // Arrange — a reload re-summon (not the initial one).
        let mut mc = InstanceMoltenCore::default();
        mc.restore_state(&doused_slots(ENCOUNTER_NOT_STARTED, ENCOUNTER_NOT_STARTED));
        mc.on_player_enter(ObjectGuid::EMPTY, &|_| 0);
        let _ = mc.take_effects();

        // Act — Majordomo arrives on the map.
        mc.on_creature_create(NPC_MAJORDOMO, ObjectGuid::EMPTY, MAJORDOMO_SUMMON);

        // Assert
        assert!(
            mc.take_effects().is_empty(),
            "a player-enter re-summon arrives silently"
        );
    }

    #[test]
    fn restored_doused_rune_relights_as_it_spawns() {
        // Arrange — a reload with the Rune of Kress doused (Magmadar's slot SPECIAL).
        let mut mc = InstanceMoltenCore::default();
        mc.restore_state(&doused_slots(ENCOUNTER_NOT_STARTED, ENCOUNTER_NOT_STARTED));

        // Act — the rune gameobject spawns at map load.
        mc.on_object_create(176_956, ObjectGuid::EMPTY);

        // Assert
        assert_eq!(
            mc.take_effects(),
            vec![MapEffect::UseDoorOrButton(176_956)],
            "a doused rune re-lights after a reload"
        );
    }

    #[test]
    fn majordomo_guard_is_four_elite_and_four_healers() {
        // The eight guards must be exactly the 4 Elite + 4 Healer of upstream's m_aBosspawnLocs, so
        // killing all eight (and only those entries) reaches the submit threshold. upstream:
        // molten_core.h (entries) + molten_core.cpp m_aBosspawnLocs.
        assert_eq!(MAJORDOMO_ADDS.len(), MAX_MAJORDOMO_ADDS as usize);
        assert_eq!(NPC_FLAMEWAKER_HEALER, 11_663);
        assert_eq!(NPC_FLAMEWAKER_ELITE, 11_664);
        let elite = MAJORDOMO_ADDS
            .iter()
            .filter(|a| a.0 == NPC_FLAMEWAKER_ELITE)
            .count();
        let healer = MAJORDOMO_ADDS
            .iter()
            .filter(|a| a.0 == NPC_FLAMEWAKER_HEALER)
            .count();
        assert_eq!((elite, healer), (4, 4), "four Elite guards + four Healers");
    }

    /// The guard must be summoned under a regime that does NOT time out while alive, or the eight
    /// Flamewakers are reaped the instant they appear and Majordomo can never be brought to submit.
    ///
    /// The previous version of this test asserted `MAJORDOMO_GUARD_DESPAWN_MS == 0` — a constant
    /// against itself. It exercised nothing, so it stayed green for the whole time the guards were
    /// summoned as `timed_ooc(0)`: a zero-length OOC lifetime, which `temp_summon_expiry` turns into
    /// a deadline of `Some(now)` and the OOC arm of `temp_summon_tick` then despawns on the first
    /// out-of-combat beat. That is in-game report 85.
    ///
    /// upstream: `SpawnMajordomo`'s `TEMPSPAWN_MANUAL_DESPAWN` guard summons.
    /// A Reset sweeps the surviving guards before re-arming the spawn — except once he has
    /// submitted, when his summon list holds Ragnaros.
    ///
    /// `AiTrigger::Reset` fires on EVADE, and `reset_state` clears `adds_spawned` so the next
    /// `update` tick summons a fresh eight. Those guards are MANUAL-despawn (they have to be, or
    /// they are reaped before the raid can fight them — report 85), so without a sweep every evade
    /// stacks another eight on top of the survivors while `adds_killed` goes back to zero. The
    /// submit threshold then recedes on each evade instead of being reached: in-game report 99,
    /// "killing all of Majordomo's adds does not make him submit so you can't get any loot and he
    /// won't teleport to Ragnaros' lair".
    ///
    /// This is a regression this project introduced: before the guards were made to persist the
    /// pile-up could not happen, because they vanished on their own.
    ///
    /// The submitted exemption is load-bearing — `case 13` of the outro summons Ragnaros as
    /// Majordomo's own summon, so an unguarded sweep on a later Reset would despawn him.
    ///
    /// Mutation-checked under nextest: inverting the predicate fails this test alone.
    #[test]
    fn a_reset_sweeps_leftover_guards_but_never_the_summoned_ragnaros() {
        assert!(
            reset_sweeps_summons(false),
            "a fresh attempt must clear guards left standing from the last one"
        );
        assert!(
            !reset_sweeps_summons(true),
            "once he has submitted his summons include Ragnaros — never sweep"
        );
    }

    /// Re-arming is what makes the sweep necessary: `reset_state` puts `adds_spawned` back to 0, so
    /// `update` will summon a fresh set on the next tick.
    #[test]
    fn reset_state_rearms_the_guard_spawn_and_clears_progress() {
        let mut ai = MajordomoAi {
            adds_spawned: MAX_MAJORDOMO_ADDS,
            adds_killed: 3,
            submitted: true,
            ..MajordomoAi::default()
        };

        ai.reset_state();

        assert_eq!(
            ai.adds_spawned, 0,
            "the next update re-summons a full guard"
        );
        assert_eq!(ai.adds_killed, 0, "progress restarts with the new set");
        assert!(!ai.submitted, "a reset un-submits him");
    }

    #[test]
    fn guards_are_summoned_under_a_regime_that_never_times_out() {
        assert_eq!(
            MAJORDOMO_GUARD_SPAWN.kind,
            TempSpawnType::ManualDespawn,
            "the guard despawns only on the script's say-so"
        );
        assert!(
            !MAJORDOMO_GUARD_SPAWN.kind.timed_while_alive(),
            "a regime that times out while alive reaps the guard before the raid can fight it"
        );
    }

    #[test]
    fn killing_every_guard_makes_majordomo_submit() {
        // The full guard of eight, killed one at a time. upstream: SummonedCreatureJustDied.
        let total = MAX_MAJORDOMO_ADDS;
        // Adds 1..=3: nothing special.
        for killed in 1..=3u8 {
            assert_eq!(
                majordomo_add_death(killed, total),
                MajordomoAddDeath::Continued {
                    last_add: false,
                    immune_poly: false,
                },
                "{killed} of {total} down: fight continues",
            );
        }
        // Half dead (4..=6): the surviving healers become polymorph-immune.
        for killed in 4..=6u8 {
            assert_eq!(
                majordomo_add_death(killed, total),
                MajordomoAddDeath::Continued {
                    last_add: false,
                    immune_poly: true,
                },
                "{killed} of {total} down: healers turn poly-immune",
            );
        }
        // Seventh: the sole surviving add is rallied.
        assert_eq!(
            majordomo_add_death(7, total),
            MajordomoAddDeath::Continued {
                last_add: true,
                immune_poly: true,
            },
            "the last add is rallied",
        );
        // Eighth: all guards dead → submit.
        assert_eq!(
            majordomo_add_death(8, total),
            MajordomoAddDeath::Submitted,
            "the eighth kill submits",
        );
    }

    #[test]
    fn submit_counts_against_the_guards_actually_summoned() {
        // If a guard failed to summon (only seven fielded), the submit must still be reachable at
        // the seventh kill — never gated on the hardcoded eight. upstream: the `size()` (not
        // MAX_MAJORDOMO_ADDS) comparison in SummonedCreatureJustDied.
        let total = 7;
        assert_eq!(
            majordomo_add_death(6, total),
            MajordomoAddDeath::Continued {
                last_add: true,
                immune_poly: true,
            },
            "with seven fielded, the sixth kill leaves the last add",
        );
        assert_eq!(
            majordomo_add_death(7, total),
            MajordomoAddDeath::Submitted,
            "with seven fielded, the seventh kill submits",
        );
    }

    #[test]
    fn reset_rearms_a_partially_killed_guard() {
        // Arrange — a partial-kill wipe: three of eight guards down, mid-outro state dirty.
        let mut ai = MajordomoAi {
            adds_spawned: MAX_MAJORDOMO_ADDS,
            adds_killed: 3,
            submitted: true,
            speech_stage: 2,
            outro_ms: Some(5_000),
            ..MajordomoAi::default()
        };

        // Act — the evade reset.
        ai.reset_state();

        // Assert — the guard re-arms (adds_spawned back to 0 so update() re-summons a fresh eight)
        // and every per-attempt counter is cleared. upstream: Reset (hardened per bug #57).
        assert_eq!(
            ai.adds_spawned, 0,
            "the guard must re-summon on the next pull"
        );
        assert_eq!(ai.adds_killed, 0);
        assert!(!ai.submitted);
        assert_eq!(ai.speech_stage, 0);
        assert_eq!(ai.outro_ms, None);
        assert_eq!(ai.reflection_ms, MAJORDOMO_REFLECTION_MS);

        // And the freshly re-armed guard of eight is winnable again: the eighth kill submits.
        assert_eq!(
            majordomo_add_death(MAX_MAJORDOMO_ADDS, MAX_MAJORDOMO_ADDS),
            MajordomoAddDeath::Submitted,
            "a re-pull after the wipe reaches the submit threshold again",
        );
    }

    /// A server stopped mid-fight must not restore a running encounter: the save/load round trip
    /// coerces `IN_PROGRESS` back to `NOT_STARTED` (the clamp lives in `decode_instance_data`, which
    /// every `restore_state` is fed from), while the doused runes' SPECIAL survives — that is what
    /// re-summons Majordomo on the next player enter.
    /// upstream: `instance_molten_core::Load`'s `if (i == IN_PROGRESS) i = NOT_STARTED` loop.
    #[test]
    fn a_crash_mid_fight_restores_the_slot_as_not_started() {
        // Arrange — Lucifron is engaged and Magmadar's rune is doused when the server stops.
        let mut mc = InstanceMoltenCore::default();
        mc.set_data(TYPE_LUCIFRON, ENCOUNTER_IN_PROGRESS);
        mc.set_data(FIRST_RUNE_BOSS, ENCOUNTER_SPECIAL);
        let saved = world_core::scripts::encode_instance_data(
            &mc.persisted_state()
                .expect("molten core persists its encounter slots"),
        );

        // Act — the instance is recreated from `instance.data` after the restart.
        let mut restored = InstanceMoltenCore::default();
        restored.restore_state(&world_core::scripts::decode_instance_data(&saved));

        // Assert — the interrupted encounter restarts; the doused rune stays doused.
        assert_eq!(restored.get_data(TYPE_LUCIFRON), ENCOUNTER_NOT_STARTED);
        assert_eq!(restored.get_data(FIRST_RUNE_BOSS), ENCOUNTER_SPECIAL);
    }

    /// Gate of Shazzrah: when his gate timer fires inside his own update, the struck player casts
    /// the 23139 teleport at him, and his AI then wipes his threat and casts Arcane Explosion. Both
    /// halves were missing — the gate was a bare dummy, and a notify to a creature whose own hook
    /// is running was dropped.
    /// upstream: `SpellEffects.cpp` `Spell::EffectDummy` (`case 23138`) and `boss_shazzrah.cpp`
    /// `ReceiveAIEvent(AI_EVENT_CUSTOM_A)`.
    #[tokio::test]
    async fn gate_of_shazzrah_pulls_him_to_a_player_then_wipes_his_threat() {
        use world_core::spells::{SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate};
        /// `TARGET_UNIT_CASTER` / `TARGET_UNIT_ENEMY`.
        const CASTER: u32 = 1;
        const ENEMY: u32 = 6;
        let spell = |id: u32, effect: i32, target: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [effect, 0, 0];
            spell.implicit_target_a = [target, 0, 0];
            spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
            spell
        };
        // A `MOD_RESISTANCE` marker aura, so a landed cast shows on its target.
        let marker = |id: u32, target: u32| {
            let mut marker = spell(id, 6, target);
            marker.apply_aura = [22, 0, 0];
            marker.misc_value = [1, 0, 0];
            marker.base_dice = [1, 0, 0];
            marker
        };
        // 23138: `TARGET_LOCATION_CASTER_SRC` + `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, a dummy
        // over every enemy around him.
        let mut gate = spell(SPELL_GATE_OF_SHAZZRAH, 3, 22);
        gate.implicit_target_b = [15, 0, 0];
        gate.radius_index = [12, 0, 0];
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(409, 1)
            .with_spells([
                gate,
                marker(SPELL_GATE_OF_SHAZZRAH_TELEPORT, ENEMY),
                marker(SPELL_ARCANE_EXPLOSION, CASTER),
            ])
            .with_spell_scripts([(
                SPELL_GATE_OF_SHAZZRAH,
                Box::new(GateOfShazzrah) as Box<dyn SpellScript>,
            )]);
        let player = map.spawn_player();
        let shazzrah = map.spawn_scripted(12_264, Box::<ShazzrahAi>::default(), |creature| {
            creature.faction = 21;
            creature.level = 63;
        });
        map.engage(shazzrah, player);
        // Every other timer fires and re-arms; the gate (30 s) is one millisecond away.
        map.update(shazzrah, 29_999);
        // The timed Arcane Explosion has fired and re-armed (at least 5 s out); clear its mark so
        // only the post-gate one can show.
        map.remove_aura(shazzrah, SPELL_ARCANE_EXPLOSION);
        map.ctx(shazzrah).add_threat(player, 1_000.0);
        assert!(
            map.threat(shazzrah, player)
                .is_some_and(|threat| threat > 0.0)
        );

        // Act — the gate opens.
        map.update(shazzrah, 1);

        // Assert
        assert_eq!(
            map.aura_casters(shazzrah, SPELL_GATE_OF_SHAZZRAH_TELEPORT),
            vec![player],
            "the struck player casts the teleport at Shazzrah"
        );
        assert_eq!(map.threat(shazzrah, player), Some(0.0), "DoResetThreat");
        assert_eq!(
            map.aura_casters(shazzrah, SPELL_ARCANE_EXPLOSION),
            vec![shazzrah],
            "the post-gate Arcane Explosion"
        );
    }

    /// As he starts the Ragnaros summon Majordomo walks out toward the lava, then turns back to
    /// face the steam vent for his summoning line. upstream: `boss_majordomo_executus.cpp`
    /// `HandleOutro` `case 11` (`MovePoint(1, 830.9636f, -814.7055f, -228.9733f)` right after
    /// `SPELL_SUMMON_RAGNAROS`) and `case 12` (`SetFacingToObject(GO_LAVA_STEAM)`).
    #[tokio::test]
    async fn majordomo_walks_to_the_lava_as_he_summons_ragnaros() {
        // Arrange — submitted, in Ragnaros' lair, at the summon beat.
        let mut map = world_core::world::testkit::ScriptHarness::new().with_map_id(409, 1);
        let majordomo = map.spawn_scripted(12_018, Box::<MajordomoAi>::default(), |_| {});
        let mut ai = MajordomoAi {
            submitted: true,
            speech_stage: 11,
            ..MajordomoAi::default()
        };

        // Act
        ai.handle_outro(&mut map.ctx(majordomo));

        // Assert
        assert_eq!(
            map.motion_kind(majordomo),
            Some(world_core::motion::motion_master::GeneratorKind::Point)
        );
    }

    /// Majordomo reacts to killing a player with his slay line (9425) or his slay sound (8036),
    /// then stays silent for 10 s; killing a creature draws nothing.
    /// upstream: `boss_majordomo_executus.cpp` (`AddOnKillText(SAY_SLAY_1)` +
    /// `AddOnKillSound(SAY_SLAY_SOUND)`) → `CombatAI::KilledUnit`.
    #[tokio::test]
    async fn majordomo_reacts_to_a_player_kill_once_per_ten_seconds() {
        /// `SMSG_MESSAGECHAT` / `SMSG_PLAY_SOUND`.
        const SMSG_MESSAGECHAT: u16 = 0x0096;
        const SMSG_PLAY_SOUND: u16 = 0x02D2;
        let reactions = |sent: Vec<u16>| {
            sent.into_iter()
                .filter(|&op| op == SMSG_MESSAGECHAT || op == SMSG_PLAY_SOUND)
                .count()
        };

        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(409, 1)
            .with_broadcast_texts([(SAY_MAJORDOMO_SLAY, "Slay line")]);
        let player = map.spawn_player();
        let majordomo = map.spawn_scripted(12_018, Box::<MajordomoAi>::default(), |_| {});
        let flamewaker = map.spawn_creature(NPC_FLAMEWAKER_ELITE, |_| {});
        let _ = map.sent_opcodes(player);

        // Act / Assert — the first player kill reacts once.
        map.dispatch(majordomo, |script, ctx| script.killed_unit(ctx, player));
        assert_eq!(reactions(map.sent_opcodes(player)), 1, "one line or sound");

        // Act / Assert — inside the 10 s cooldown he is silent.
        map.update(majordomo, 9_999);
        let _ = map.sent_opcodes(player);
        map.dispatch(majordomo, |script, ctx| script.killed_unit(ctx, player));
        assert_eq!(reactions(map.sent_opcodes(player)), 0, "on cooldown");

        // Act / Assert — a creature victim never reacts, cooldown or not.
        map.update(majordomo, 1);
        let _ = map.sent_opcodes(player);
        map.dispatch(majordomo, |script, ctx| script.killed_unit(ctx, flamewaker));
        assert_eq!(reactions(map.sent_opcodes(player)), 0, "players only");

        // Act / Assert — once the cooldown is out, the next player kill reacts again.
        map.dispatch(majordomo, |script, ctx| script.killed_unit(ctx, player));
        assert_eq!(reactions(map.sent_opcodes(player)), 1);
    }

    /// Ragnaros reacts to killing a player with his slay line (7626) at most once every ten
    /// seconds, never to killing a creature, and never once he is dead.
    /// upstream: `boss_ragnaros.cpp` (`AddOnKillText(SAY_KILL)`) → `CombatAI::KilledUnit`.
    #[tokio::test]
    async fn ragnaros_reacts_to_a_player_kill_once_per_ten_seconds() {
        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(409, 1)
            .with_broadcast_texts([(SAY_RAGNAROS_KILL, "Slay line")]);
        let player = map.spawn_player();
        let ragnaros = map.spawn_scripted(NPC_RAGNAROS, Box::<RagnarosAi>::default(), |_| {});
        let son = map.spawn_creature(NPC_SON_OF_FLAME, |_| {});

        // Act / Assert
        crate::base::combat_ai::assert_reacts_to_player_kills_once_per_ten_seconds(
            &mut map, ragnaros, player, son, "Ragnaros",
        );
    }

    /// A wipe on any Molten Core boss releases its slot when the boss gets home: six bosses write
    /// FAIL, Magmadar/Geddon/Shazzrah write `NOT_STARTED`. Left `IN_PROGRESS`, the instance reports
    /// "encounter in progress" and the area lock turns every returning player away with
    /// `ZONE_IN_COMBAT`.
    /// upstream: `JustReachedHome` in `boss_lucifron.cpp`, `boss_gehennas.cpp`, `boss_magmadar.cpp`,
    /// `boss_baron_geddon.cpp`, `boss_shazzrah.cpp`, `boss_sulfuron_harbinger.cpp`, `boss_golemagg.cpp`,
    /// `boss_garr.cpp`, `boss_majordomo_executus.cpp`.
    #[tokio::test]
    async fn every_boss_releases_its_slot_when_it_reaches_home_after_a_wipe() {
        let bosses: [(&str, u32, u32, Box<dyn CreatureScript>); 9] = [
            (
                "Lucifron",
                12_118,
                TYPE_LUCIFRON,
                Box::<LucifronAi>::default(),
            ),
            (
                "Magmadar",
                11_982,
                TYPE_MAGMADAR,
                Box::<MagmadarAi>::default(),
            ),
            (
                "Gehennas",
                12_259,
                TYPE_GEHENNAS,
                Box::<GehennasAi>::default(),
            ),
            ("Garr", 12_057, TYPE_GARR, Box::<GarrAi>::default()),
            (
                "Shazzrah",
                12_264,
                TYPE_SHAZZRAH,
                Box::<ShazzrahAi>::default(),
            ),
            ("Geddon", 12_056, TYPE_GEDDON, Box::<GeddonAi>::default()),
            (
                "Golemagg",
                11_988,
                TYPE_GOLEMAGG,
                Box::<GolemaggAi>::default(),
            ),
            (
                "Sulfuron",
                12_098,
                TYPE_SULFURON,
                Box::<SulfuronAi>::default(),
            ),
            (
                "Majordomo",
                NPC_MAJORDOMO,
                TYPE_MAJORDOMO,
                Box::<MajordomoAi>::default(),
            ),
        ];
        for (name, entry, slot, script) in bosses {
            // Arrange — the boss is pulled.
            let mut map = world_core::world::testkit::ScriptHarness::new()
                .with_map_id(409, 1)
                .with_map_script(Box::<InstanceMoltenCore>::default());
            let player = map.spawn_player();
            let boss = map.spawn_scripted(entry, script, |_| {});
            map.engage(boss, player);
            assert_eq!(map.map_data(slot), ENCOUNTER_IN_PROGRESS, "{name} pulled");

            // Act — the raid wipes and the boss walks home.
            map.evade(boss);
            map.reach_home(boss);

            // Assert
            let expected = if matches!(slot, TYPE_MAGMADAR | TYPE_GEDDON | TYPE_SHAZZRAH) {
                ENCOUNTER_NOT_STARTED
            } else {
                ENCOUNTER_FAIL
            };
            assert_eq!(map.map_data(slot), expected, "{name} reached home");
        }
    }
}

#[cfg(test)]
mod cast_flag_tests {
    use shared::ObjectGuid;
    use world_core::scripts::CreatureScript;
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        GolemaggAi, MajordomoAi, NPC_MAJORDOMO, NPC_RAGNAROS, NPC_SON_OF_FLAME, RagnarosAi,
        SPELL_LAVA_SHIELD, SPELL_MAGMA_SPLASH, SPELL_MAJORDOMO_TELEPORT_SELF,
        SPELL_SON_DOUBLE_ATTACK,
    };

    /// Golemagg the Incinerator.
    const NPC_GOLEMAGG: u32 = 11_988;

    /// `SMSG_SPELL_START` / `SMSG_SPELL_GO`.
    const SMSG_SPELL_START: u16 = 0x0131;
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// A visual-less self aura, so a triggered cast of it sends no packet at all while an
    /// untriggered one is announced.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw any cast announced.
    fn saw_a_cast(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer)
            .into_iter()
            .any(|op| op == SMSG_SPELL_START || op == SMSG_SPELL_GO)
    }

    /// A Son of Flame takes Double Attack and Lava Shield as TRIGGERED casts its AI makes, each only
    /// while it does not carry it already.
    ///
    /// upstream: `boss_ragnaros.cpp` `boss_ragnarosAI::JustSummoned` (:173-174,
    /// `DoCastSpellIfCan(nullptr, …, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`)
    #[tokio::test]
    async fn a_son_of_flame_buffs_itself_with_triggered_casts() {
        let mut map = ScriptHarness::new().with_map_id(409, 1).with_spells([
            self_aura(SPELL_SON_DOUBLE_ATTACK),
            self_aura(SPELL_LAVA_SHIELD),
        ]);
        let player = map.spawn_player();
        let ragnaros = map.spawn_creature(NPC_RAGNAROS, |_| {});
        let son = map.spawn_creature(NPC_SON_OF_FLAME, |_| {});
        let _ = map.sent_opcodes(player);

        RagnarosAi::default().on_summoned(&mut map.ctx(ragnaros), son, NPC_SON_OF_FLAME);

        assert_eq!(map.aura_casters(son, SPELL_SON_DOUBLE_ATTACK), vec![son]);
        assert_eq!(map.aura_casters(son, SPELL_LAVA_SHIELD), vec![son]);
        assert!(!saw_a_cast(&mut map, player), "both casts are triggered");
    }

    /// Golemagg's reset self-buffs are cast at NO unit: a unit-target stand-in for Magma Splash has
    /// nothing to land on, where naming Golemagg would have put it on him.
    ///
    /// upstream: `boss_golemagg.cpp` `boss_golemaggAI::Reset` (:70,
    /// `DoCastSpellIfCan(nullptr, SPELL_MAGMA_SPLASH, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`) →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (check targets, :5076-5079)
    #[tokio::test]
    async fn golemaggs_reset_buffs_name_no_unit() {
        let mut splash = self_aura(SPELL_MAGMA_SPLASH);
        splash.implicit_target_a = [TARGET_UNIT, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(409, 1)
            .with_spells([splash]);
        let golemagg = map.spawn_creature(NPC_GOLEMAGG, |_| {});

        GolemaggAi::default().reset(&mut map.ctx(golemagg));

        assert!(
            map.aura_casters(golemagg, SPELL_MAGMA_SPLASH).is_empty(),
            "CastSpell(nullptr) names no unit for a unit-target spell"
        );
    }

    /// Majordomo's outro teleport names Majordomo himself: an exclude-caster stand-in aimed at its
    /// caster that way is refused.
    ///
    /// upstream: `boss_majordomo_executus.cpp` `boss_majordomoAI::UpdateAI` speech `case 4` (:283,
    /// `DoCastSpellIfCan(m_creature, SPELL_TELEPORT_SELF)`) → classic/src/game/Spells/Spell.cpp
    /// `Spell::CheckCast` (:4902-4908)
    #[tokio::test]
    async fn majordomos_outro_teleport_names_himself() {
        let mut teleport = self_aura(SPELL_MAJORDOMO_TELEPORT_SELF);
        teleport.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new()
            .with_map_id(409, 1)
            .with_spells([teleport]);
        let majordomo = map.spawn_creature(NPC_MAJORDOMO, |_| {});
        let mut ai = MajordomoAi {
            submitted: true,
            speech_stage: 4,
            ..MajordomoAi::default()
        };

        ai.handle_outro(&mut map.ctx(majordomo));

        assert!(
            map.aura_casters(majordomo, SPELL_MAJORDOMO_TELEPORT_SELF)
                .is_empty(),
            "CastSpell(m_creature) of an exclude-caster spell is refused"
        );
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

    /// The Reset/Aggro self-buffs upstream casts `CAST_TRIGGERED | CAST_AURA_NOT_PRESENT` go out
    /// only while the creature lacks the aura.
    /// upstream: `boss_magmadar.cpp` `Reset` (`SPELL_MAGMASPIT`), `boss_golemagg.cpp` `Reset`
    /// (`SPELL_MAGMA_SPLASH`, `SPELL_DOUBLE_ATTACK`, `SPELL_GOLEMAGG_TRUST`) /
    /// `mob_core_ragerAI::Reset` (`SPELL_THRASH`), `boss_garr.cpp` `Aggro`
    /// (`SPELL_SEPARATION_ANXIETY`) / `mob_fireswornAI::Reset` (`SPELL_THRASH`, `SPELL_IMMOLATE`),
    /// `boss_majordomo_executus.cpp` `Aggro` (`SPELL_SEPARATION_ANXIETY`, `SPELL_AEGIS`),
    /// `boss_ragnaros.cpp` `Reset` (`SPELL_MELT_WEAPON`, `SPELL_ELEMENTAL_FIRE`)
    #[tokio::test]
    async fn molten_core_buffs_are_cast_only_while_absent() {
        type Cast = fn(&mut ScriptCtx<'_>);
        let cases: [(u32, Cast); 12] = [
            (SPELL_MAGMA_SPIT, |ctx| MagmadarAi::default().reset(ctx)),
            (SPELL_MAGMA_SPLASH, |ctx| GolemaggAi::default().reset(ctx)),
            (SPELL_GOLEMAGG_DOUBLE_ATTACK, |ctx| {
                GolemaggAi::default().reset(ctx);
            }),
            (SPELL_GOLEMAGG_TRUST, |ctx| GolemaggAi::default().reset(ctx)),
            (SPELL_THRASH, |ctx| CoreRagerAi::default().reset(ctx)),
            (SPELL_SEPARATION_ANXIETY, |ctx| {
                let me = ctx.me();
                GarrAi::default().aggro(ctx, me);
            }),
            (SPELL_FIRESWORN_THRASH, |ctx| FireswornAi.reset(ctx)),
            (SPELL_FIRESWORN_IMMOLATE, |ctx| FireswornAi.reset(ctx)),
            (SPELL_MAJORDOMO_SEPARATION_ANXIETY, |ctx| {
                let me = ctx.me();
                MajordomoAi::default().aggro(ctx, me);
            }),
            (SPELL_AEGIS, |ctx| {
                let me = ctx.me();
                MajordomoAi::default().aggro(ctx, me);
            }),
            (SPELL_MELT_WEAPON, |ctx| RagnarosAi::default().reset(ctx)),
            (SPELL_ELEMENTAL_FIRE, |ctx| RagnarosAi::default().reset(ctx)),
        ];
        for (spell, cast) in cases {
            let mut map = ScriptHarness::new()
                .with_map_id(409, 1)
                .with_spells([visible_self_aura(spell)]);
            let player = map.spawn_player();
            let unit = map.spawn_creature(NPC_CORE_RAGER, |_| {});
            map.apply_aura(unit, unit, spell);
            let _ = map.sent_opcodes(player);

            cast(&mut map.ctx(unit));

            assert!(
                map.spell_go_targets(player, spell).is_empty(),
                "{spell}: the aura already up keeps the cast from going out"
            );
        }
    }

    /// Majordomo's outro teleport and Ragnaros summon, and Ragnaros's emerge, are untriggered
    /// casts: announced with `SMSG_SPELL_START`.
    /// upstream: `boss_majordomo_executus.cpp` `UpdateAI` speech `case 4`
    /// (`DoCastSpellIfCan(m_creature, SPELL_TELEPORT_SELF)`) / `case 11` (`DoCastSpellIfCan(nullptr,
    /// SPELL_SUMMON_RAGNAROS)`), `boss_ragnaros.cpp` (`DoCastSpellIfCan(m_creature,
    /// SPELL_RAGNA_EMERGE)`)
    #[tokio::test]
    async fn majordomo_and_ragnaros_scene_casts_are_untriggered() {
        for (spell, stage) in [
            (SPELL_MAJORDOMO_TELEPORT_SELF, 4),
            (SPELL_SUMMON_RAGNAROS, 11),
        ] {
            let mut map = ScriptHarness::new()
                .with_map_id(409, 1)
                .with_spells([visible_self_aura(spell)]);
            let player = map.spawn_player();
            let majordomo = map.spawn_creature(NPC_MAJORDOMO, |_| {});
            let _ = map.sent_opcodes(player);
            let mut ai = MajordomoAi {
                submitted: true,
                speech_stage: stage,
                ..MajordomoAi::default()
            };
            ai.handle_outro(&mut map.ctx(majordomo));
            assert!(
                map.sent_opcodes(player).contains(&SMSG_SPELL_START),
                "{spell} is announced"
            );
        }

        let mut map = ScriptHarness::new()
            .with_map_id(409, 1)
            .with_spells([visible_self_aura(SPELL_RAGNA_EMERGE)]);
        let player = map.spawn_player();
        let ragnaros = map.spawn_creature(NPC_RAGNAROS, |_| {});
        let _ = map.sent_opcodes(player);
        let mut ai = RagnarosAi {
            phase: RagnarosPhase::Emerging,
            ..RagnarosAi::default()
        };
        ai.handle_phase_transition(&mut map.ctx(ragnaros));
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Ragnaros Emerge is announced"
        );
    }
}
