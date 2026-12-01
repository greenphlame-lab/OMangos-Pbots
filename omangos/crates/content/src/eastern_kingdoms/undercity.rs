//! Undercity: Lady Sylvanas Windrunner — the Banshee Queen's ranged-hunter boss kit.
//!
//! She opens with an aggro wail, summons skeletal adds, and rotates Black Arrow / Multi-Shot /
//! Shoot at range. Her signature move is Fade: she vanishes, repositions well behind her victim,
//! and zeroes her shot timers for five seconds so her volley resumes from the new angle.
//!
//! Adaptations (faithful-functional): the upstream `MoveFollow(victim, 30 yd, angle)` is reproduced
//! by relocating her to a point 30 yd out from the victim along the bearing she already holds — the
//! same "fall back to 30 yards" result without a follow-generator. Straying out of her combat area
//! leans on the engine's leash radius (the C++ `EnterEvadeIfOutOfCombatArea`).
//!
//! upstream: vmangos `src/scripts/eastern_kingdoms/undercity/undercity.cpp` [`boss_sylvanasAI`]
//! (cmangos inert/missing).

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// Summon Skeleton — conjures her undead adds. upstream: spell `20464`.
const SPELL_SUMMON_SKEL: u32 = 20_464;
/// Fade — the vanish that drops her threat for the reposition. upstream: spell `20672`.
const SPELL_FADE: u32 = 20_672;
/// Black Arrow — her damage-over-time shot. upstream: spell `20733`.
const SPELL_BLACK_ARROW: u32 = 20_733;
/// Multi-Shot — the spread volley. upstream: spell `20735`.
const SPELL_MULTI_SHOT: u32 = 20_735;
/// Shoot — her basic ranged attack. upstream: spell `20463`.
const SPELL_SHOOT: u32 = 20_463;
/// The banshee wail she lets out on engage. upstream: `PlayDistanceSound(5886)` (played here via
/// `play_sound`, the `ScriptCtx` self-sound verb).
const SOUND_AGGRO: u32 = 5886;

/// How far behind the victim she falls back on a Fade. upstream: the `30.0f` `MoveFollow` distance.
const FADE_REPOSITION_YARDS: f32 = 30.0;
/// How long she holds the post-Fade pause before resuming her rotation. upstream: `m_uiFadedTimer`.
const FADED_PAUSE_MS: u32 = 5_000;

/// upstream: `boss_sylvanasAI` — Lady Sylvanas's ranged rotation with the Fade reposition.
#[expect(
    clippy::struct_field_names,
    reason = "every ability tracks its own *_timer cooldown"
)]
pub struct LadySylvanasWindrunnerAi {
    /// Time left on the Summon Skeleton cooldown. upstream: `m_uiSummSkelTimer`.
    summon_skel_timer: u32,
    /// Time left before the next Fade. upstream: `m_uiFadeTimer`.
    fade_timer: u32,
    /// Remaining post-Fade pause; `0` when she is not mid-Fade. upstream: `m_uiFadedTimer`.
    faded_timer: u32,
    /// Time left on the Black Arrow cooldown. upstream: `m_uiBlackArrowTimer`.
    black_arrow_timer: u32,
    /// Time left on the Multi-Shot cooldown. upstream: `m_uiMultiShotTimer`.
    multi_shot_timer: u32,
    /// Time left on the Shoot cooldown. upstream: `m_uiShootTimer`.
    shoot_timer: u32,
}

impl Default for LadySylvanasWindrunnerAi {
    fn default() -> Self {
        Self {
            summon_skel_timer: 25_000,
            fade_timer: 50_000,
            faded_timer: 0,
            black_arrow_timer: 15_000,
            multi_shot_timer: 10_000,
            shoot_timer: 10_000,
        }
    }
}

impl CreatureScript for LadySylvanasWindrunnerAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: `EnterCombat` plays the banshee wail across the room.
        ctx.play_sound(SOUND_AGGRO);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: the post-Fade pause halts the rotation; once it elapses she clears her movement
        // and resumes shooting from the new position.
        if self.faded_timer != 0 {
            if self.faded_timer > diff {
                self.faded_timer -= diff;
                return;
            }
            self.faded_timer = 0;
            ctx.move_idle();
        }

        let Some(victim) = ctx.victim() else {
            return;
        };

        if self.summon_skel_timer <= diff {
            if ctx.cast(ctx.me(), SPELL_SUMMON_SKEL) {
                self.summon_skel_timer = 25_000;
            }
        } else {
            self.summon_skel_timer -= diff;
        }

        if self.fade_timer <= diff {
            if ctx.cast(ctx.me(), SPELL_FADE) {
                Self::fall_back_from(ctx, victim);
                self.fade_timer = 50_000;
                // upstream: zero every shot timer so the volley re-opens after the pause.
                self.black_arrow_timer = 0;
                self.multi_shot_timer = 0;
                self.shoot_timer = 0;
                self.faded_timer = FADED_PAUSE_MS;
            }
        } else {
            self.fade_timer -= diff;
        }

        if self.black_arrow_timer <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_BLACK_ARROW)
            {
                self.black_arrow_timer = 15_000;
            }
        } else {
            self.black_arrow_timer -= diff;
        }

        if self.multi_shot_timer <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_MULTI_SHOT)
            {
                self.multi_shot_timer = 10_000;
            }
        } else {
            self.multi_shot_timer -= diff;
        }

        if self.shoot_timer <= diff {
            if ctx.cast(victim, SPELL_SHOOT) {
                self.shoot_timer = 10_000;
            }
        } else {
            self.shoot_timer -= diff;
        }
    }
}

impl LadySylvanasWindrunnerAi {
    /// Relocate Sylvanas to a point [`FADE_REPOSITION_YARDS`] out from the victim, along the bearing
    /// from the victim toward her current position — the faithful-functional stand-in for the
    /// upstream `MoveFollow(victim, 30 yd, angle)` fall-back. No-op if either position is unknown.
    fn fall_back_from(ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        let (Some((vx, vy, vz, _)), (mx, my, _, _)) = (ctx.unit_position(victim), ctx.position())
        else {
            return;
        };
        let (dx, dy) = (mx - vx, my - vy);
        let dist = dx.hypot(dy);
        // Degenerate (stacked) case: fall back along the victim's facing-away axis isn't knowable
        // here, so hold position rather than teleport to NaN.
        if dist < f32::EPSILON {
            return;
        }
        let scale = FADE_REPOSITION_YARDS / dist;
        ctx.move_to(vx + dx * scale, vy + dy * scale, vz);
    }
}
