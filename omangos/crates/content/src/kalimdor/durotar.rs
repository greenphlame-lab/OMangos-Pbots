//! `npc_lazy_peon`: the sleeping Valley of Trials peon (quest 5441, "Lazy Peons"). It
//! dozes under a Lazy Peon Sleep aura until a player's Awaken Peon spell — or its own wake
//! timer — rouses it, whereupon it shuffles to the nearest lumber pile, kneels, chops the
//! tree, and eventually trudges back to its spawn to fall asleep again.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/durotar.cpp`
//! [`npc_lazy_peonAI`] (+ the `AwakenPeon` spell script, folded into [`spell_hit`]).
//!
//! A player-woken peon runs to the pile; a self-woken one walks. `SetFacingTo(spawn)` updates
//! the stored facing without a live turn (see [`ScriptCtx::set_facing`]).

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, POINT_MOTION_TYPE, WAYPOINT_MOTION_TYPE};
use world_core::world::ScriptCtx;

/// "Ow! Ok, I'll get back to work, $N!" upstream: `SAY_PEON_AWOKEN`.
const SAY_PEON_AWOKEN: i32 = -1_000_795;

/// Chopping-loop sound. upstream: `SOUND_PEON_WORK`.
const SOUND_PEON_WORK: u32 = 6197;
/// One of the two woken-by-player grunts. upstream: `SOUND_PEON_AWAKE_1`.
const SOUND_PEON_AWAKE_1: u32 = 6292;
/// The other woken-by-player grunt. upstream: `SOUND_PEON_AWAKE_2`.
const SOUND_PEON_AWAKE_2: u32 = 6294;

/// The doze aura the peon self-casts. upstream: `SPELL_PEON_SLEEP`.
const SPELL_PEON_SLEEP: u32 = 17_743;
/// The player's rouse spell (a dummy; its only job is to land on the peon).
/// upstream: `SPELL_AWAKEN_PEON`.
const SPELL_AWAKEN_PEON: u32 = 19_938;

/// The peon's own entry — the kill credit a woken peon grants. upstream: `NPC_SLEEPING_PEON`.
const NPC_SLEEPING_PEON: u32 = 10_556;
/// The lumber pile the peon walks to. upstream: `GO_LUMBERPILE`.
const GO_LUMBERPILE: u32 = 175_784;

/// Clears a looping emote state (cancel chopping / stand idle). `HandleEmote` routes this
/// state id to `UNIT_NPC_EMOTESTATE`. upstream: `EMOTE_STATE_NONE`.
const EMOTE_STATE_NONE: u32 = 30;
/// The wood-chopping loop. upstream: `EMOTE_STATE_WORK_CHOPWOOD`.
const EMOTE_STATE_WORK_CHOPWOOD: u32 = 234;
/// The one-shot kneel-down at the pile. A command emote, sent as `SMSG_EMOTE`.
/// upstream: `EMOTE_ONESHOT_KNEEL`.
const EMOTE_ONESHOT_KNEEL: u32 = 16;

/// The lumber-pile point id passed to `MovePoint`. upstream: case `1`.
const POINT_LUMBER_PILE: u32 = 1;
/// The spawn point id passed to `MovePoint`. upstream: case `2`.
const POINT_SPAWN: u32 = 2;

/// Wake-up window: 1m40s–2m, the sleep aura's own lifetime. upstream: `urand(100000, 120000)`.
fn wake_timer() -> u32 {
    rand::rng().random_range(100_000..=120_000)
}

/// Stay-asleep-for window once roused-then-idle: 1m20s, "confirmed blizzlike".
/// upstream: the fixed `80000`.
const SLEEP_TIMER_MS: u32 = 80_000;

/// How long the peon chops before heading back to the pile. upstream: `urand(25000, 30000)`.
fn chop_timer() -> u32 {
    rand::rng().random_range(25_000..=30_000)
}

/// Delay between reaching the pile and kneeling, to let the grunt finish. upstream: `2500`.
const KNEEL_DELAY_MS: u32 = 2500;
/// How long the kneel animation is held at the pile. upstream: `3000`.
const GET_UP_DELAY_MS: u32 = 3000;
/// Search radius for the lumber pile. upstream: the `15.0f` in `GetClosestGameObjectWithEntry`.
const LUMBER_PILE_RANGE: f32 = 15.0;
/// The gap the peon leaves between itself and the pile. upstream: `CONTACT_DISTANCE`.
const CONTACT_DISTANCE: f32 = 1.0;

/// upstream: `npc_lazy_peonAI`. Exactly one of `wake_ms`/`sleep_ms` runs at a time (the C++
/// `RestartWakeTimer`/`RestartSleepTimer` invariant); the others are independent stage timers.
#[derive(Default)]
pub struct LazyPeonAi {
    /// Counts down to falling asleep on its own (the post-rouse idle clock).
    sleep_ms: u32,
    /// Counts down to waking on its own.
    wake_ms: u32,
    /// Counts down while chopping the tree.
    chop_ms: u32,
    /// Counts down to kneeling once at the pile.
    kneel_ms: u32,
    /// Counts down while kneeling, before getting up to chop.
    getup_ms: u32,
    /// Whether the peon has reached the pile (gates the kneel). upstream: `m_bIsAtPile`.
    at_pile: bool,
    /// The spawn point captured at reset (`GetRespawnCoord`): `(x, y, z, orientation)`.
    spawn: Option<(f32, f32, f32, f32)>,
}

impl LazyPeonAi {
    /// upstream: `RestartWakeTimer` — only the wake timer runs afterward.
    fn restart_wake_timer(&mut self) {
        self.wake_ms = wake_timer();
        self.sleep_ms = 0;
    }

    /// upstream: `RestartSleepTimer` — only the sleep timer runs afterward.
    fn restart_sleep_timer(&mut self) {
        self.sleep_ms = SLEEP_TIMER_MS;
        self.wake_ms = 0;
    }

    /// Rouses the peon: a player wake grants kill credit and a grunt; a self-wake is silent.
    /// Either way it drops the sleep aura, restarts the sleep clock, and heads to the pile.
    /// upstream: `Awaken` (`SetWalk(false)` when a player woke it, `SetWalk(true)` otherwise).
    fn awaken(&mut self, ctx: &mut ScriptCtx<'_>, waker: Option<ObjectGuid>) {
        if let Some(player) = waker {
            ctx.script_text(SAY_PEON_AWOKEN, Some(player));
            let grunt = if rand::rng().random::<bool>() {
                SOUND_PEON_AWAKE_1
            } else {
                SOUND_PEON_AWAKE_2
            };
            ctx.play_sound(grunt);
            ctx.set_walk(false);
            ctx.kill_credit(player, NPC_SLEEPING_PEON);
        } else {
            ctx.set_walk(true);
        }
        ctx.remove_aura(SPELL_PEON_SLEEP);
        self.restart_sleep_timer();
        self.go_lumber_pile(ctx);
    }

    /// Walks to the nearest lumber pile and arms the kneel. upstream: `GoLumberPile`.
    fn go_lumber_pile(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(pile) = ctx.nearest_gameobject_guid(GO_LUMBERPILE, LUMBER_PILE_RANGE) else {
            tracing::warn!(
                entry = GO_LUMBERPILE,
                "no lumber pile in range of a lazy peon"
            );
            return;
        };
        ctx.set_emote_state(EMOTE_STATE_NONE); // cancel chopping
        // upstream: `pLumber->GetContactPoint(m_creature, fX, fY, fZ, CONTACT_DISTANCE)` +
        // `MovePoint(1, fX, fY, fZ)` — the pile's edge, not its centre.
        ctx.move_to_contact_point(pile, CONTACT_DISTANCE, POINT_LUMBER_PILE);
        self.chop_ms = 0;
        self.kneel_ms = KNEEL_DELAY_MS;
    }
}

impl CreatureScript for LazyPeonAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Reset runs on spawn, where the live position is the respawn coord.
        self.spawn = Some(ctx.position());
        self.restart_wake_timer();
        self.getup_ms = 0;
        self.kneel_ms = 0;
        self.chop_ms = 0;
        self.at_pile = false;
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: AwakenPeon::OnCheckCast + OnEffectExecute — a player's Awaken Peon, and
        // only while the peon is actually asleep (carries the sleep aura).
        if spell != SPELL_AWAKEN_PEON || !caster.is_player() || !ctx.has_aura(SPELL_PEON_SLEEP) {
            return;
        }
        self.awaken(ctx, Some(caster));
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // upstream: MovementInform.
        if move_type == POINT_MOTION_TYPE && point_id != 0 {
            match point_id {
                POINT_LUMBER_PILE => {
                    // upstream: SetWalk(true) (run→walk) + m_bIsAtPile = true.
                    ctx.set_walk(true);
                    self.at_pile = true;
                }
                POINT_SPAWN => {
                    ctx.move_idle();
                    ctx.set_emote_state(EMOTE_STATE_NONE);
                    if let Some((.., orientation)) = self.spawn {
                        ctx.set_facing(orientation);
                    }
                    let me = ctx.me();
                    ctx.cast(me, SPELL_PEON_SLEEP);
                    self.restart_wake_timer();
                }
                _ => {}
            }
        } else if move_type == WAYPOINT_MOTION_TYPE {
            // Reached the tree: stop, grunt, and start chopping.
            ctx.move_idle();
            ctx.play_sound(SOUND_PEON_WORK);
            ctx.set_emote_state(EMOTE_STATE_WORK_CHOPWOOD);
            self.chop_ms = chop_timer();
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the stage timers, then the mutually-exclusive sleep/wake pair,
        // checked in this order each tick.
        if self.getup_ms != 0 {
            if self.getup_ms <= diff {
                self.getup_ms = 0;
                ctx.set_emote_state(EMOTE_STATE_NONE);
                ctx.walk_waypoints(); // MoveWaypoint → the tree
                self.at_pile = false;
            } else {
                self.getup_ms -= diff;
            }
        }

        if self.kneel_ms != 0 {
            if self.kneel_ms <= diff {
                if self.at_pile {
                    self.kneel_ms = 0;
                    ctx.emote(EMOTE_ONESHOT_KNEEL);
                    self.getup_ms = GET_UP_DELAY_MS;
                } else {
                    // Not at the pile yet — re-check next tick. upstream: m_uiKneelTimer = 1.
                    self.kneel_ms = 1;
                }
            } else {
                self.kneel_ms -= diff;
            }
        }

        if self.chop_ms != 0 {
            if self.chop_ms <= diff {
                self.chop_ms = 0;
                self.go_lumber_pile(ctx);
            } else {
                self.chop_ms -= diff;
            }
        }

        if self.sleep_ms != 0 {
            if self.sleep_ms <= diff {
                self.sleep_ms = 0;
                if let Some((x, y, z, _)) = self.spawn {
                    ctx.move_to_point(x, y, z, POINT_SPAWN);
                }
                self.at_pile = false;
                self.getup_ms = 0;
                self.kneel_ms = 0;
                self.chop_ms = 0;
            } else {
                self.sleep_ms -= diff;
            }
        }

        if self.wake_ms != 0 {
            if self.wake_ms <= diff {
                self.awaken(ctx, None);
            } else {
                // Re-apply the doze aura if it expired (its lifetime ≈ the wake window).
                if !ctx.has_aura(SPELL_PEON_SLEEP) {
                    let me = ctx.me();
                    ctx.cast(me, SPELL_PEON_SLEEP);
                }
                self.wake_ms -= diff;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{chop_timer, wake_timer};

    #[test]
    fn wake_timer_stays_within_the_reference_window() {
        // Arrange / Act / Assert: upstream urand(100000, 120000), inclusive.
        for _ in 0..10_000 {
            let t = wake_timer();
            assert!(
                (100_000..=120_000).contains(&t),
                "wake timer {t} outside [100000, 120000]"
            );
        }
    }

    #[test]
    fn chop_timer_stays_within_the_reference_window() {
        // Arrange / Act / Assert: upstream urand(25000, 30000), inclusive.
        for _ in 0..10_000 {
            let t = chop_timer();
            assert!(
                (25_000..=30_000).contains(&t),
                "chop timer {t} outside [25000, 30000]"
            );
        }
    }
}

#[cfg(test)]
mod lumber_pile_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{GO_LUMBERPILE, LazyPeonAi};

    /// A Lazy Peon.
    const NPC_LAZY_PEON: u32 = 10_556;

    /// The peon walks up to the lumber pile's edge — its contact point — not into its middle.
    /// upstream: `durotar.cpp` `npc_lazy_peonAI::GoLumberPile` —
    /// `pLumber->GetContactPoint(m_creature, fX, fY, fZ, CONTACT_DISTANCE)` + `MovePoint(1, …)`.
    #[tokio::test]
    async fn the_peon_stops_at_the_lumber_piles_edge() {
        // Arrange — the pile ten yards east of the peon.
        let mut map = ScriptHarness::new();
        map.load_grid_at(0.0, 0.0);
        let peon = map.spawn_creature(NPC_LAZY_PEON, |_| {});
        map.spawn_gameobject(GO_LUMBERPILE, |go| go.position.x = 10.0);
        let mut ai = LazyPeonAi::default();

        // Act
        ai.go_lumber_pile(&mut map.ctx(peon));

        // Assert — it heads for a point short of the pile, between the two.
        let (x, _, _) = map
            .point_destination(peon)
            .expect("the peon walks to the pile");
        assert!(x > 0.0 && x < 9.5, "stops at the pile's edge, got x = {x}");
    }
}
