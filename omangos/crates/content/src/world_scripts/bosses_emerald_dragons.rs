//! The Emerald Dream world dragons (Ysondre, Emeriss, Lethon, Taerar). All four share a base AI —
//! the Mark of Nature aura + per-kill brand, the Seeping Fog summons, Noxious Breath, Tail Sweep, and
//! a special ability fired at 75%/50%/25% health — over which each dragon layers its own kit.
//!
//! This module ports the shared base ([`EmeraldCommon`]) and all four dragons:
//! **Ysondre** (Lightning Wave + Demented Druids), **Emeriss** (Corruption of Earth + Putrid
//! Mushrooms), **Taerar** (Arcane Blast + Bellowing Roar, with a banish-until-shades-dead phase),
//! and **Lethon** (Shadow Bolt Whirl + Draw Spirit, which summons a [`SpiritShadeAi`] heal-add for
//! every player hit). Raid-unverifiable (no solo session reaches a world dragon), so ported
//! literally from the C++. Each dragon's `just_died` feeds the shared green-dragon rotation
//! (`crate::world_state::EmeraldDragons`): the fourth death arms a 30-hour respawn that re-rolls
//! which dragon roams which point. The summons (Seeping Fog, Demented Druids, Shades of Taerar) are
//! the cast spells' own data-driven effects.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/bosses_emerald_dragons.cpp`
//! [`boss_emerald_dragonAI`], [`boss_ysondreAI`], [`boss_emerissAI`], [`boss_taerarAI`],
//! [`boss_lethonAI`], [`npc_spirit_shadeAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

/// upstream: the shared `SPELL_*`.
const SPELL_MARK_OF_NATURE_PLAYER: u32 = 25_040;
const SPELL_MARK_OF_NATURE_AURA: u32 = 25_041;
const SPELL_SEEPING_FOG_R: u32 = 24_813;
const SPELL_SEEPING_FOG_L: u32 = 24_814;
const SPELL_NOXIOUS_BREATH: u32 = 24_818;
const SPELL_TAILSWEEP: u32 = 15_847;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// The Mark of Nature aura, cast on aggro (it stuns marked players who resurrect). upstream:
/// `boss_emerald_dragonAI::EnterCombat`.
fn cast_mark_aura(ctx: &mut ScriptCtx<'_>) {
    ctx.cast_triggered_at_self(SPELL_MARK_OF_NATURE_AURA);
}

/// Brands a slain player with Mark of Nature: the player casts the brand on itself, on the dragon's
/// behalf. upstream: `boss_emerald_dragonAI::KilledUnit` — `pVictim->CastSpell(pVictim,
/// SPELL_MARK_OF_NATURE_PLAYER, TRIGGERED_OLD_TRIGGERED, nullptr, nullptr,
/// m_creature->GetObjectGuid())`.
fn mark_killed_player(ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
    if ctx.unit_entry(victim) == 0 {
        let me = ctx.me();
        ctx.creature_cast_triggered_for_at_self(victim, SPELL_MARK_OF_NATURE_PLAYER, me);
    }
}

/// Records this dragon's death in the shared green-dragon rotation: once all four world bosses have
/// fallen, the world-state subsystem arms a 30-hour respawn that re-rolls which dragon roams where
/// (the survivor of the shuffle taking the Duskwood patrol path). upstream:
/// `boss_emerald_dragonAI::JustDied`
/// (`sWorldState.HandleExternalEvent(GetEntry() - NPC_YSONDRE + CUSTOM_EVENT_YSONDRE_DIED)`).
fn record_rotation_death(ctx: &mut ScriptCtx<'_>) {
    let entry = ctx.entry();
    ctx.set_emerald_dragon_died(entry);
}

/// Sends a creature the dragon summoned at the closest enemy on its own threat list. upstream:
/// `boss_emerald_dragonAI::JustSummoned` — `summoned->AI()->AttackClosestEnemy()`.
fn send_summon_at_closest_enemy(ctx: &mut ScriptCtx<'_>, summon: ObjectGuid) {
    ctx.make_attack_closest_enemy(summon);
}

/// The shared base of all four emerald dragons. upstream: `boss_emerald_dragonAI`.
struct EmeraldCommon {
    /// Specials fire at 75/50/25% — this counts how many have triggered (1→3). upstream:
    /// `m_uiEventCounter`.
    event_counter: u8,
    seeping_fog_ms: u32,
    noxious_breath_ms: u32,
    tailsweep_ms: u32,
}

impl EmeraldCommon {
    fn new() -> Self {
        EmeraldCommon {
            event_counter: 1,
            seeping_fog_ms: 30_000,
            noxious_breath_ms: urand(9_000, 12_000),
            tailsweep_ms: urand(10_000, 20_000),
        }
    }

    /// Whether the next 75/50/25% special is due at `health_pct` (a 0.0–1.0 fraction). upstream:
    /// the `GetHealthPercent() < 100 - counter * 25` check, scaled to our fractional health.
    fn special_due(&self, health_pct: f32) -> bool {
        health_pct < 1.0 - f32::from(self.event_counter) * 0.25
    }

    /// Records that a special fired. upstream: `++m_uiEventCounter`.
    fn special_fired(&mut self) {
        self.event_counter += 1;
    }

    /// The shared timed abilities (Seeping Fog, Noxious Breath, Tail Sweep). upstream: the shared
    /// `UpdateAI` tail.
    fn tick(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let me = ctx.me();
        if self.seeping_fog_ms <= diff {
            ctx.cast_triggered_at_self(SPELL_SEEPING_FOG_R);
            ctx.cast_triggered_at_self(SPELL_SEEPING_FOG_L);
            self.seeping_fog_ms = 60_000;
        } else {
            self.seeping_fog_ms -= diff;
        }
        if self.noxious_breath_ms <= diff {
            if ctx.cast(me, SPELL_NOXIOUS_BREATH) {
                self.noxious_breath_ms = urand(9_000, 12_000);
            }
        } else {
            self.noxious_breath_ms -= diff;
        }
        if self.tailsweep_ms <= diff {
            if ctx.cast(me, SPELL_TAILSWEEP) {
                self.tailsweep_ms = urand(10_000, 30_000);
            }
        } else {
            self.tailsweep_ms -= diff;
        }
    }
}

/// upstream: the `SAY_*` / `SPELL_*` of `boss_ysondreAI`.
const SAY_YSONDRE_AGGRO: i32 = -1_000_360;
const SAY_SUMMON_DRUIDS: i32 = -1_000_361;
const SPELL_LIGHTNING_WAVE: u32 = 24_819;
const SPELL_SUMMON_DRUIDS: u32 = 24_796;

/// upstream: `boss_ysondreAI` — Lightning Wave on a random foe, and a Demented Druid summon at each
/// 75/50/25% threshold.
pub struct YsondreAi {
    common: EmeraldCommon,
    lightning_wave_ms: u32,
}

impl Default for YsondreAi {
    fn default() -> Self {
        YsondreAi {
            common: EmeraldCommon::new(),
            lightning_wave_ms: 12_000,
        }
    }
}

impl CreatureScript for YsondreAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = YsondreAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_YSONDRE_AGGRO, None);
        cast_mark_aura(ctx);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        mark_killed_player(ctx, victim);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        send_summon_at_closest_enemy(ctx, summon);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        record_rotation_death(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Summon Demented Druids at each health threshold.
        if self.common.special_due(ctx.health_pct()) {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SUMMON_DRUIDS) {
                ctx.script_text(SAY_SUMMON_DRUIDS, None);
                self.common.special_fired();
            }
        }
        // Lightning Wave on a random foe.
        if self.lightning_wave_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_LIGHTNING_WAVE)
            {
                self.lightning_wave_ms = urand(7_000, 12_000);
            }
        } else {
            self.lightning_wave_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: the `SAY_*` / `SPELL_*` of `boss_emerissAI`.
const SAY_EMERISS_AGGRO: i32 = -1_000_401;
const SAY_CAST_CORRUPTION: i32 = -1_000_402;
const SPELL_VOLATILE_INFECTION: u32 = 24_928;
const SPELL_CORRUPTION_OF_EARTH: u32 = 24_910;
/// Summons a Putrid Mushroom (a poison-trap GO) where a slain player falls. upstream:
/// `SPELL_PUTRID_MUSHROOM`.
const SPELL_PUTRID_MUSHROOM: u32 = 24_904;
/// Clears any lingering mushrooms on a fresh pull (wipe cleanup). upstream: `SPELL_DESPAWN_MUSHROOMS`.
const SPELL_DESPAWN_MUSHROOMS: u32 = 24_958;

/// upstream: `boss_emerissAI` — Corruption of Earth at the thresholds, Volatile Infection on a random
/// foe, and a Putrid Mushroom planted on each player it kills.
pub struct EmerissAi {
    common: EmeraldCommon,
    volatile_infection_ms: u32,
}

impl Default for EmerissAi {
    fn default() -> Self {
        EmerissAi {
            common: EmeraldCommon::new(),
            volatile_infection_ms: 12_000,
        }
    }
}

impl CreatureScript for EmerissAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = EmerissAi::default();
        // Clear any mushrooms left from a wipe. upstream: the Reset DESPAWN_MUSHROOMS cast.
        ctx.cast_triggered_at_self(SPELL_DESPAWN_MUSHROOMS);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_EMERISS_AGGRO, None);
        cast_mark_aura(ctx);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // A slain player is both marked and used to plant a Putrid Mushroom: the player casts it
        // on itself, on Emeriss's behalf. upstream: `boss_emerissAI::KilledUnit` —
        // `pVictim->CastSpell(pVictim, SPELL_PUTRID_MUSHROOM, TRIGGERED_OLD_TRIGGERED, nullptr,
        // nullptr, m_creature->GetObjectGuid())`.
        if ctx.unit_entry(victim) == 0 {
            let me = ctx.me();
            ctx.creature_cast_triggered_for_at_self(victim, SPELL_PUTRID_MUSHROOM, me);
        }
        mark_killed_player(ctx, victim);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        send_summon_at_closest_enemy(ctx, summon);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        record_rotation_death(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Corruption of Earth at each health threshold.
        if self.common.special_due(ctx.health_pct()) {
            let me = ctx.me();
            if ctx.cast(me, SPELL_CORRUPTION_OF_EARTH) {
                ctx.script_text(SAY_CAST_CORRUPTION, None);
                self.common.special_fired();
            }
        }
        // Volatile Infection on a random foe.
        if self.volatile_infection_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_VOLATILE_INFECTION)
            {
                self.volatile_infection_ms = urand(7_000, 12_000);
            }
        } else {
            self.volatile_infection_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: the `SAY_*` / `SPELL_*` / `NPC_*` of `boss_taerarAI`.
const SAY_TAERAR_AGGRO: i32 = -1_000_399;
const SAY_SUMMON_SHADE: i32 = -1_000_400;
const SPELL_ARCANE_BLAST: u32 = 24_857;
const SPELL_BELLOWING_ROAR: u32 = 22_686;
/// The three Shade summons (one per slot/orientation). upstream: `SPELL_SUMMON_SHADE_1..3`.
const SPELL_SUMMON_SHADE: [u32; 3] = [24_841, 24_842, 24_843];
/// Stuns Taerar until the shades die or the timer runs out. upstream: `SPELL_SELF_STUN`.
const SPELL_SELF_STUN: u32 = 24_883;
/// Clears any lingering shades on a fresh pull (wipe cleanup). upstream: `SPELL_DESPAWN_SHADES`.
const SPELL_DESPAWN_SHADES: u32 = 24_886;
/// The Shade of Taerar add. upstream: `NPC_SHADE_OF_TAERAR`.
const NPC_SHADE_OF_TAERAR: u32 = 15_302;
/// While banished, Taerar is unselectable. upstream: `UNIT_FLAG_UNINTERACTIBLE`.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// How long Taerar stays banished if the shades are not all killed. upstream: the `60000`.
const SHADES_TIMEOUT_MS: u32 = 60_000;

/// upstream: `boss_taerarAI` — Arcane Blast + Bellowing Roar, with a banish phase at each
/// 75/50/25% threshold: Taerar stuns and hides itself, summons three Shades, and only returns to
/// the fight once all three die (or after 60s).
pub struct TaerarAi {
    common: EmeraldCommon,
    arcane_blast_ms: u32,
    bellowing_roar_ms: u32,
    /// Countdown of the banish phase (ms); `0` means not banished. upstream:
    /// `m_uiShadesTimeoutTimer`.
    shades_timeout_ms: u32,
    /// How many of the three Shades have died this banish. upstream: `m_uiShadesDead`.
    shades_dead: u8,
}

impl Default for TaerarAi {
    fn default() -> Self {
        TaerarAi {
            common: EmeraldCommon::new(),
            arcane_blast_ms: 12_000,
            bellowing_roar_ms: 30_000,
            shades_timeout_ms: 0,
            shades_dead: 0,
        }
    }
}

impl TaerarAi {
    /// Ends the banish: clears the stun, makes Taerar selectable again, and resets the shade
    /// bookkeeping. upstream: `boss_taerarAI::DoUnbanishBoss`.
    fn unbanish(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.remove_aura(SPELL_SELF_STUN);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        self.shades_timeout_ms = 0;
        self.shades_dead = 0;
    }
}

impl CreatureScript for TaerarAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = TaerarAi::default();
        // Drop the banish flag and clear any shades left from a wipe. upstream: the Reset body.
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.cast_triggered_at_self(SPELL_DESPAWN_SHADES);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_TAERAR_AGGRO, None);
        cast_mark_aura(ctx);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        mark_killed_player(ctx, victim);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        send_summon_at_closest_enemy(ctx, summon);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        record_rotation_death(ctx);
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry == NPC_SHADE_OF_TAERAR {
            self.shades_dead += 1;
            if self.shades_dead == 3 {
                self.unbanish(ctx);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Banish + summon three Shades at each health threshold. The cast can only succeed while
        // not already banished, so gate the attempt on it (the C++ relies on the stun cast
        // failing while the aura is up). upstream: `DoSpecialDragonAbility`.
        if self.shades_timeout_ms == 0 && self.common.special_due(ctx.health_pct()) {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SELF_STUN) {
                for spell in SPELL_SUMMON_SHADE {
                    ctx.cast_triggered_at_self(spell);
                }
                ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
                ctx.script_text(SAY_SUMMON_SHADE, None);
                self.shades_timeout_ms = SHADES_TIMEOUT_MS;
                self.common.special_fired();
            }
        }
        // While banished, run only the unbanish countdown — no other spells or melee.
        // upstream: `UpdateDragonAI` returning false while `m_uiShadesTimeoutTimer` is set.
        if self.shades_timeout_ms > 0 {
            if self.shades_timeout_ms <= diff {
                self.unbanish(ctx);
            } else {
                self.shades_timeout_ms -= diff;
            }
            return;
        }
        // Arcane Blast on a random foe.
        if self.arcane_blast_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_ARCANE_BLAST)
            {
                self.arcane_blast_ms = urand(7_000, 12_000);
            }
        } else {
            self.arcane_blast_ms -= diff;
        }
        // Bellowing Roar.
        if self.bellowing_roar_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_BELLOWING_ROAR) {
                self.bellowing_roar_ms = urand(20_000, 30_000);
            }
        } else {
            self.bellowing_roar_ms -= diff;
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: the `SAY_*` / `SPELL_*` / `NPC_*` of `boss_lethonAI` + `npc_spirit_shadeAI`.
const SAY_LETHON_AGGRO: i32 = -1_000_666;
const SAY_DRAW_SPIRIT: i32 = -1_000_667;
/// A periodic aura that whirls a fan of shadow bolts every 2s. upstream: `SPELL_SHADOW_BOLT_WIRL`.
const SPELL_SHADOW_BOLT_WIRL: u32 = 24_834;
/// The area drain that summons a Spirit Shade for each player it hits. upstream: `SPELL_DRAW_SPIRIT`.
const SPELL_DRAW_SPIRIT: u32 = 24_811;
/// Lethon. upstream: `NPC_LETHON`.
const NPC_LETHON: u32 = 14_888;
/// The Spirit Shade add (`npc_spirit_shade`). upstream: `NPC_SPIRIT_SHADE`.
const NPC_SPIRIT_SHADE: u32 = 15_261;
/// The shade's heal-on-reach of Lethon. upstream: `SPELL_DARK_OFFERING`.
const SPELL_DARK_OFFERING: u32 = 24_804;
/// The shade's self-cast spectral visual. upstream: `SPELL_SPIRIT_SHAPE_VISUAL`.
const SPELL_SPIRIT_SHAPE_VISUAL: u32 = 24_809;
/// How long a Spirit Shade lives if it never reaches Lethon. upstream: the `60 * IN_MILLISECONDS`.
const SHADE_DESPAWN_MS: u32 = 60_000;
/// The shade stays hidden and still this long before it reveals and moves. upstream:
/// `m_uiInitialMovementTimer = 3 * IN_MILLISECONDS`.
const SHADE_INITIAL_MOVEMENT_MS: u32 = 3_000;

/// upstream: `boss_lethonAI` — Shadow Bolt Whirl on aggro, and at each 75/50/25% threshold a Draw
/// Spirit that summons a Spirit Shade ([`SpiritShadeAi`]) for every player it hits; each shade
/// drifts back to Lethon and heals him.
pub struct LethonAi {
    common: EmeraldCommon,
}

impl Default for LethonAi {
    fn default() -> Self {
        LethonAi {
            common: EmeraldCommon::new(),
        }
    }
}

impl CreatureScript for LethonAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = LethonAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_LETHON_AGGRO, None);
        cast_mark_aura(ctx);
        ctx.cast_triggered_at_self(SPELL_SHADOW_BOLT_WIRL);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        mark_killed_player(ctx, victim);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        send_summon_at_closest_enemy(ctx, summon);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        record_rotation_death(ctx);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // Each player Draw Spirit lands on summons a Spirit Shade on top of itself (the player,
        // not Lethon, is its summoner), which wears its visual on behalf of that player (the
        // player is the visual's original caster). upstream: `boss_lethonAI::SpellHitTarget` —
        // `pTarget->SummonCreature(NPC_SPIRIT_SHADE, 0, 0, 0, pTarget->GetOrientation(),
        // TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, 60 * IN_MILLISECONDS, ..., true)` then
        // `pSummoned->CastSpell(pSummoned, SPELL_SPIRIT_SHAPE_VISUAL, TRIGGERED_OLD_TRIGGERED,
        // nullptr, nullptr, pTarget->GetObjectGuid())`.
        if spell == SPELL_DRAW_SPIRIT
            && ctx.unit_entry(target) == 0
            && let Some(shade) = ctx.summon_on_top_of(
                target,
                NPC_SPIRIT_SHADE,
                TempSpawn::timed_or_dead(SHADE_DESPAWN_MS),
            )
        {
            ctx.summon_self_cast_for_on_landing(shade, SPELL_SPIRIT_SHAPE_VISUAL, target);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Draw Spirit at each health threshold.
        if self.common.special_due(ctx.health_pct()) {
            let me = ctx.me();
            if ctx.cast(me, SPELL_DRAW_SPIRIT) {
                ctx.script_text(SAY_DRAW_SPIRIT, None);
                self.common.special_fired();
            }
        }
        self.common.tick(ctx, diff);
    }
}

/// upstream: `npc_spirit_shadeAI` — a Spirit Shade summoned by Lethon's Draw Spirit. It spawns
/// hidden, reveals after a short delay, drifts to Lethon, and on reaching him casts Dark Offering
/// to heal him before fading. Killing it before it arrives denies the heal.
pub struct SpiritShadeAi {
    /// Time left hidden-and-still before the shade reveals and starts moving (ms). upstream:
    /// `m_uiInitialMovementTimer`.
    initial_ms: u32,
    /// Whether the shade has reached Lethon and healed (it then fades). upstream: `m_bHasHealed`.
    healed: bool,
}

impl Default for SpiritShadeAi {
    fn default() -> Self {
        SpiritShadeAi {
            initial_ms: SHADE_INITIAL_MOVEMENT_MS,
            healed: false,
        }
    }
}

impl CreatureScript for SpiritShadeAi {
    /// upstream: `boss_lethon`'s shade: `AttackStart(Unit*) override { }`.
    fn refuses_attack(&self) -> bool {
        true
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = SpiritShadeAi::default();
        // Spawn hidden; the reveal comes after the initial delay. The spectral visual is cast by
        // the shade on behalf of the drained player (`LethonAi::spell_hit_target`).
        // upstream: `Reset` (`SetVisibility(VISIBILITY_OFF)`).
        ctx.set_invisible(true);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Stay hidden and still until the initial timer elapses, then reveal. upstream: the
        // `m_uiInitialMovementTimer` gate in `UpdateAI`.
        if self.initial_ms > 0 {
            if self.initial_ms <= diff {
                ctx.set_invisible(false);
                self.initial_ms = 0;
            } else {
                self.initial_ms -= diff;
                return;
            }
        }
        if self.healed {
            return;
        }
        // Drift toward Lethon; on reaching him, heal and fade. upstream: the `MoveInLineOfSight`
        // chase, re-expressed as a per-tick poll (the shade has no other behaviour).
        let Some(lethon) = ctx.nearest_creature(NPC_LETHON, 100.0) else {
            return;
        };
        if ctx.within_dist(lethon, 3.0) {
            if ctx.cast(lethon, SPELL_DARK_OFFERING) {
                self.healed = true;
                ctx.despawn_after(1_000);
            }
        } else if let Some(pos) = ctx.unit_position(lethon) {
            ctx.move_to(pos.0, pos.1, pos.2);
        }
    }
}

#[cfg(test)]
mod cast_target_tests {
    use world_core::spells::{
        SPELL_ATTR_EX_EXCLUDE_CASTER, SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate,
    };
    use world_core::world::testkit::ScriptHarness;

    use super::{
        LethonAi, NPC_LETHON, NPC_SPIRIT_SHADE, SPELL_DRAW_SPIRIT, SPELL_MARK_OF_NATURE_AURA,
        SPELL_MARK_OF_NATURE_PLAYER, SPELL_SPIRIT_SHAPE_VISUAL, SpiritShadeAi, YsondreAi,
    };

    /// Ysondre's entry.
    const NPC_YSONDRE: u32 = 14_887;

    /// A marker aura on `TARGET_UNIT_CASTER` standing in for `id`, so the unit it lands on shows.
    fn self_marker(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_MOD_RESISTANCE`.
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [22, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// The dragon's Mark of Nature aura is cast NAMING the dragon: an exclude-caster spell aimed at
    /// its caster that way is refused. upstream: `boss_emerald_dragonAI::EnterCombat` —
    /// `DoCastSpellIfCan(m_creature, SPELL_MARK_OF_NATURE_AURA, CAST_TRIGGERED)` →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4902-4908).
    #[tokio::test]
    async fn the_mark_of_nature_aura_names_the_dragon() {
        // Arrange
        let mut aura = self_marker(SPELL_MARK_OF_NATURE_AURA);
        aura.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new().with_spells([aura]);
        let dragon = map.spawn_scripted(NPC_YSONDRE, Box::<YsondreAi>::default(), |_| {});
        let player = map.spawn_player();

        // Act
        map.dispatch(dragon, |script, ctx| script.aggro(ctx, player));

        // Assert
        assert!(
            map.aura_casters(dragon, SPELL_MARK_OF_NATURE_AURA)
                .is_empty(),
            "CastSpell(m_creature) of an exclude-caster spell is refused"
        );
    }

    /// A player the dragon slays brands ITSELF with Mark of Nature on the dragon's behalf, so the
    /// self-targeted brand lands on the player, not on the dragon. upstream:
    /// `boss_emerald_dragonAI::KilledUnit` — `pVictim->CastSpell(pVictim,
    /// SPELL_MARK_OF_NATURE_PLAYER, TRIGGERED_OLD_TRIGGERED, nullptr, nullptr,
    /// m_creature->GetObjectGuid())`.
    #[tokio::test]
    async fn a_slain_player_brands_itself() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_marker(SPELL_MARK_OF_NATURE_PLAYER)]);
        let dragon = map.spawn_scripted(NPC_YSONDRE, Box::<YsondreAi>::default(), |_| {});
        let player = map.spawn_player();

        // Act
        map.dispatch(dragon, |script, ctx| script.killed_unit(ctx, player));

        // Assert
        assert!(
            map.aura_casters(dragon, SPELL_MARK_OF_NATURE_PLAYER)
                .is_empty(),
            "not on the dragon"
        );
        assert_eq!(
            map.aura_casters(player, SPELL_MARK_OF_NATURE_PLAYER).len(),
            1,
            "the brand lands on the player"
        );
    }

    /// The Spirit Shade Draw Spirit raises wears its visual on behalf of the player it was drawn
    /// from: that player is the cast's original caster, so the visual's aura is calculated by the
    /// player — a stand-in periodic visual takes the player's `SPELLMOD_ACTIVATION_TIME` (-2 s on
    /// a 4 s period). upstream: `boss_lethonAI::SpellHitTarget` — `pSummoned->CastSpell(pSummoned,
    /// SPELL_SPIRIT_SHAPE_VISUAL, TRIGGERED_OLD_TRIGGERED, nullptr, nullptr,
    /// pTarget->GetObjectGuid())` → classic/src/game/Spells/SpellEffects.cpp
    /// `Spell::EffectApplyAura` (:1741-1746, `GetAffectiveCaster`).
    #[tokio::test]
    async fn the_spirit_shade_wears_its_visual_for_the_drained_player() {
        use world_core::auras::AURA_ADD_FLAT_MODIFIER;
        use world_core::spells::{SPELLFAMILY_SHAMAN, SPELLMOD_ACTIVATION_TIME};
        /// A spellmod passive standing in for the player's: -2 s on the visual's tick period.
        const QUICKENING: u32 = 905_301;
        const FAMILY_FLAG: u32 = 0x20;
        // Arrange
        let mut visual = self_marker(SPELL_SPIRIT_SHAPE_VISUAL);
        visual.family_name = SPELLFAMILY_SHAMAN;
        visual.family_flags = u64::from(FAMILY_FLAG);
        // `SPELL_AURA_PERIODIC_TRIGGER_SPELL` every 4 s.
        visual.apply_aura = [23, 0, 0];
        visual.effect_trigger_spell = [905_302, 0, 0];
        visual.amplitude = [4_000, 0, 0];
        let mut quickening = self_marker(QUICKENING);
        quickening.family_name = SPELLFAMILY_SHAMAN;
        quickening.apply_aura = [AURA_ADD_FLAT_MODIFIER, 0, 0];
        quickening.misc_value = [
            i32::try_from(SPELLMOD_ACTIVATION_TIME).expect("op fits"),
            0,
            0,
        ];
        quickening.item_type = [FAMILY_FLAG, 0, 0];
        quickening.base_points = [-2_001, 0, 0];
        let mut map = ScriptHarness::new().with_spells([visual, quickening]);
        let lethon = map.spawn_scripted(NPC_LETHON, Box::<LethonAi>::default(), |_| {});
        let player = map.spawn_player();
        map.apply_aura(player, player, QUICKENING);
        let shade = map.next_summon_guid(NPC_SPIRIT_SHADE);

        // Act
        map.dispatch(lethon, |script, ctx| {
            script.spell_hit_target(ctx, player, SPELL_DRAW_SPIRIT);
        });
        map.land_scripted_summon(shade, lethon, Box::<SpiritShadeAi>::default());

        // Assert
        assert_eq!(
            map.aura_periods(shade, SPELL_SPIRIT_SHAPE_VISUAL),
            vec![std::time::Duration::from_secs(2)],
            "the shade wears one visual, calculated by the drained player"
        );
    }

    /// The drained PLAYER summons the Spirit Shade, on top of itself: Lethon is not its summoner,
    /// so his `JustSummoned` (the dragons' "attack your closest enemy") never reaches it.
    /// upstream: `boss_lethonAI::SpellHitTarget` — `pTarget->SummonCreature(NPC_SPIRIT_SHADE, 0, 0,
    /// 0, pTarget->GetOrientation(), TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, 60 * IN_MILLISECONDS, ...,
    /// forcedOnTop = true)` → classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature`
    /// (:2050-2054, the summoner's own spot at distance 0)
    #[tokio::test]
    async fn the_drained_player_summons_the_spirit_shade_on_top_of_itself() {
        let mut map = ScriptHarness::new();
        let lethon = map.spawn_scripted(NPC_LETHON, Box::<LethonAi>::default(), |_| {});
        let player = map.spawn_player_at(12.0, -4.0, 1.0);

        map.dispatch(lethon, |script, ctx| {
            script.spell_hit_target(ctx, player, SPELL_DRAW_SPIRIT);
        });

        let requests = map.summon_requests();
        let [shade] = requests.as_slice() else {
            panic!("one shade summoned: {requests:?}");
        };
        assert_eq!(shade.entry, NPC_SPIRIT_SHADE);
        assert_eq!(shade.summoner, player, "the drained player is the summoner");
        assert_eq!(
            (shade.position.x, shade.position.y, shade.position.z),
            (12.0, -4.0, 1.0),
            "on top of the player"
        );
    }

    /// Every creature an emerald dragon summons (Dream Fog, Demented Druid Spirits, Shades of
    /// Taerar) is sent at the closest enemy on its own threat list the moment it lands.
    /// upstream: `bosses_emerald_dragons.cpp` `boss_emerald_dragonAI::JustSummoned` (:88-91,
    /// `summoned->AI()->AttackClosestEnemy()`) → `classic/src/game/AI/BaseAI/UnitAI.cpp`
    /// `UnitAI::AttackClosestEnemy` (:876-888)
    #[tokio::test]
    async fn each_dragons_summon_attacks_its_closest_enemy() {
        use super::{EmerissAi, TaerarAi};
        use world_core::scripts::CreatureScript;
        type MakeScript = fn() -> Box<dyn CreatureScript>;
        let dragons: [(u32, MakeScript); 4] = [
            (NPC_YSONDRE, || Box::<YsondreAi>::default()),
            (14_889, || Box::<EmerissAi>::default()),
            (NPC_LETHON, || Box::<LethonAi>::default()),
            (14_890, || Box::<TaerarAi>::default()),
        ];
        for (entry, script) in dragons {
            let mut map = ScriptHarness::new();
            let dragon = map.spawn_scripted(entry, script(), |_| {});
            let far = map.spawn_player_at(30.0, 0.0, 0.0);
            let near = map.spawn_player_at(3.0, 0.0, 0.0);
            let summon = map.spawn_creature(15_224, |creature| creature.faction = 14);
            map.ctx(summon).add_threat(far, 100.0);
            map.ctx(summon).add_threat(near, 1.0);

            map.dispatch(dragon, |script, ctx| {
                script.on_summoned(ctx, summon, 15_224);
            });

            assert_eq!(
                map.ctx(summon).victim(),
                Some(near),
                "dragon {entry}: AttackClosestEnemy"
            );
        }
    }
}
