//! The per-bot **movement arbiter**: one movement owner per tick.
//!
//! A bot's tick runs several behaviour trees back to back — the FSM's primary tree, the encounter
//! overlay, the maintenance tree — plus the command / RTSC consumers ahead of them. Each of them may
//! issue a movement op (`move_to` / `chase` / `follow` / `stop_moving` / `set_travel_target`), and
//! before the arbiter every one of those ops reached the server immediately: the last caller won,
//! and two callers that disagreed restarted the bot's spline every tick (loot ↔ follow, flee ↔
//! follow, behind ↔ front chase, line-of-sight walk ↔ chase …). Thirty-odd ad-hoc dedup windows grew up
//! around individual pairs; none of them could see the other callers.
//!
//! The arbiter replaces "last caller wins" with "highest class wins, and holds":
//!
//! * While a tick's window is open ([`MovementArbiter::begin`] .. [`MovementArbiter::finish`]) every
//!   movement op is **buffered** instead of applied. The request carries the *class* of the code
//!   that issued it ([`MoveClass`]), set by the tick orchestrator / the behaviour-tree decorator
//!   around a subtree — leaves keep calling the same `World` ops and never see the arbiter.
//! * At the end of the tick only the highest-class request is applied (within one class the last
//!   request wins, which preserves the old "the overlay runs after the primary tree" intent).
//! * **Commitment:** the applied goal holds for [`MIN_DWELL_MS`] — a different goal of the same or a
//!   lower class is dropped inside that window; only a strictly higher class pre-empts it.
//! * **Same goal is a no-op:** a re-request of the committed goal (same op, point within
//!   [`SAME_POINT_YD`], same target with ~the same offset) is not re-applied while the bot is already
//!   doing it, so a leaf re-issuing its move every tick never restarts the spline.
//!
//! Outside a window (a leaf ticked directly by a unit test, a host-side command between ticks) the
//! ops pass straight through, exactly as before.
//!
//! The arbiter is pure state: the `World` implementation that owns it (the native world, the mock)
//! routes its movement ops through [`World::movement_intercept`](crate::World::movement_intercept)
//! and applies the winner in [`World::movement_flush`](crate::World::movement_flush).
//!
//! **The decision log** (design D32, "see why"): while [`MovementArbiter::set_logging`] is on — the
//! inspection service turns it on only for the bot being watched — every request offered in a
//! window is recorded with its class, goal and requester ([`MovementArbiter::set_source`]), and
//! [`MovementArbiter::finish`] stamps each one with its [`ArbiterOutcome`]: applied, already in
//! effect, held by the commitment, outranked by a stronger class, or superseded by a later request
//! of its own class. Off, the log costs one branch per request and allocates nothing. The whole log
//! — the types, the fields, the bookkeeping — exists only in a `bot-debug` build; a default
//! (production) build compiles none of it.

/// Who is asking for a movement, ordered by authority: a later variant pre-empts an earlier one.
///
/// The order is the design contract (`docs/design/bot-role-and-raid-coordination.md`): a player's
/// command beats everything; running out of a hazard / fleeing beats any tactic; the coordinator or
/// encounter script's positioning beats the generic combat positioning; fighting beats trailing the
/// master; trailing the master beats looting/gathering; and idle wandering yields to all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MoveClass {
    /// Idle / autonomous wandering, travel to a self-chosen purpose, town errands.
    #[default]
    Idle,
    /// Walking to a corpse / chest / gathering node.
    Loot,
    /// Trailing the master (formation follow, catch-up travel).
    Follow,
    /// Generic combat positioning (chase, range keeping, behind/flank, line-of-sight walk).
    Combat,
    /// Coordinator / encounter-script / group-leash positioning.
    Coordinator,
    /// Flee / hazard avoidance.
    Flee,
    /// An explicit player command (chat command, RTSC waypoint).
    Commanded,
}

/// One movement goal — the payload of a buffered movement op.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveGoal {
    /// `World::move_to`.
    MoveTo { x: f32, y: f32, z: f32 },
    /// `World::move_to_avoiding_mobs`.
    MoveAvoiding { x: f32, y: f32, z: f32, except: u64 },
    /// `World::follow`.
    Follow { target: u64, dist: f32, angle: f32 },
    /// `World::chase`.
    Chase { target: u64, dist: f32, angle: f32 },
    /// `World::stop_moving`.
    Stop,
    /// `World::set_travel_target` (the core travel executor's destination).
    Travel { map: u32, x: f32, y: f32, z: f32 },
}

/// A re-requested point within this many yards of the committed one is the same goal. Matches the
/// core's own `start_bot_move` 2-yard point dedup.
pub const SAME_POINT_YD: f32 = 2.0;
/// A re-requested follow/chase offset within this many yards of the committed one is the same goal.
pub const SAME_OFFSET_YD: f32 = 1.0;
/// A re-requested follow/chase angle within this many radians of the committed one is the same goal.
pub const SAME_ANGLE_RAD: f32 = 0.35;
/// How long an applied goal holds against a different goal of the same or a lower class.
pub const MIN_DWELL_MS: u64 = 1_000;
/// How often an in-effect [`MoveGoal::MoveAvoiding`] is handed to the world again. Every other goal
/// in effect is left alone, but a route around mobs goes stale as the bot walks it — the mobs it
/// skirted move and new ones come into range — so the world must see the request again to decide
/// whether to re-plan (it keeps the leg unless the bot has walked 20 yards of it, upstream's
/// `SetAvoidAreaAction::isUseful`).
pub const AVOID_REFRESH_MS: u64 = 1_000;

impl MoveGoal {
    /// Whether `other` asks for the same movement as `self`, within the tolerances above.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        fn near(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
            (ax - bx).hypot(ay - by) <= SAME_POINT_YD
        }
        fn same_offset(ad: f32, aa: f32, bd: f32, ba: f32) -> bool {
            let mut diff = (aa - ba).rem_euclid(core::f32::consts::TAU);
            if diff > core::f32::consts::PI {
                diff = core::f32::consts::TAU - diff;
            }
            (ad - bd).abs() <= SAME_OFFSET_YD && diff <= SAME_ANGLE_RAD
        }
        match (*self, *other) {
            (Self::MoveTo { x, y, .. }, Self::MoveTo { x: ox, y: oy, .. }) => near(x, y, ox, oy),
            (
                Self::MoveAvoiding { x, y, except, .. },
                Self::MoveAvoiding {
                    x: ox,
                    y: oy,
                    except: oe,
                    ..
                },
            ) => except == oe && near(x, y, ox, oy),
            (
                Self::Follow {
                    target,
                    dist,
                    angle,
                },
                Self::Follow {
                    target: ot,
                    dist: od,
                    angle: oa,
                },
            )
            | (
                Self::Chase {
                    target,
                    dist,
                    angle,
                },
                Self::Chase {
                    target: ot,
                    dist: od,
                    angle: oa,
                },
            ) => target == ot && same_offset(dist, angle, od, oa),
            (Self::Stop, Self::Stop) => true,
            (
                Self::Travel { map, x, y, .. },
                Self::Travel {
                    map: om,
                    x: ox,
                    y: oy,
                    ..
                },
            ) => map == om && near(x, y, ox, oy),
            _ => false,
        }
    }
}

/// A buffered or applied movement request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveRequest {
    /// The requester's authority.
    pub class: MoveClass,
    /// What it asked for.
    pub goal: MoveGoal,
}

/// What the arbiter did with one request offered in a tick window (the decision log).
#[cfg(feature = "bot-debug")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArbiterOutcome {
    /// The winner, applied to the server this tick.
    Applied,
    /// The winner, but it asks for the goal already in effect — not re-applied (no spline restart).
    AlreadyInEffect,
    /// The winner, but the committed goal (`held_by`) still holds it off: a different goal of the
    /// same or a lower class inside [`MIN_DWELL_MS`].
    HeldByCommitment {
        /// The class of the goal that holds.
        held_by: MoveClass,
        /// How long that goal has held so far, ms.
        held_for_ms: u64,
    },
    /// Dropped: a strictly stronger class asked for movement this tick.
    Outranked {
        /// The winning class.
        by: MoveClass,
    },
    /// Dropped: a later request of the same class replaced it (within a class the last one wins).
    Superseded,
    /// Not yet decided (the window is still open).
    Pending,
}

#[cfg(feature = "bot-debug")]
impl ArbiterOutcome {
    /// A short, stable label for the inspector (`"applied"`, `"held"`, `"outranked"` …).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::AlreadyInEffect => "already in effect",
            Self::HeldByCommitment { .. } => "held by commitment",
            Self::Outranked { .. } => "outranked",
            Self::Superseded => "superseded",
            Self::Pending => "pending",
        }
    }

    /// Whether this request is the tick's winner (applied or not).
    #[must_use]
    pub const fn is_winner(self) -> bool {
        matches!(
            self,
            Self::Applied | Self::AlreadyInEffect | Self::HeldByCommitment { .. }
        )
    }
}

/// One row of the arbiter's decision log: a request offered this tick and what became of it.
#[cfg(feature = "bot-debug")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArbiterLogEntry {
    /// The request (class + goal).
    pub request: MoveRequest,
    /// Who issued it — the behaviour-tree node / tick phase that was running
    /// ([`MovementArbiter::set_source`]); `""` when unknown.
    pub source: &'static str,
    /// What the arbiter did with it.
    pub outcome: ArbiterOutcome,
}

/// The goal the arbiter last applied, and when.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Committed {
    request: MoveRequest,
    applied_at_ms: u64,
    /// When the goal was last (re-)applied to the world — for [`AVOID_REFRESH_MS`].
    refreshed_at_ms: u64,
}

/// Per-bot movement arbitration state (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct MovementArbiter {
    /// A tick window is open: movement ops are buffered.
    open: bool,
    /// The window's clock, ms.
    now_ms: u64,
    /// The class stamped on requests issued now.
    class: MoveClass,
    /// The best request buffered this tick.
    pending: Option<MoveRequest>,
    /// The goal last applied.
    committed: Option<Committed>,
    /// Set while the winner is being applied, so the `World` op it re-enters passes through.
    applying: bool,
    /// Movement ops applied by the arbiter since it was created (inspection / tests).
    applied: u64,
    /// The decision log is being recorded (only for a bot under inspection).
    #[cfg(feature = "bot-debug")]
    logging: bool,
    /// The requester stamped on requests issued now (decision log only).
    #[cfg(feature = "bot-debug")]
    source: &'static str,
    /// This window's requests and their outcomes (decision log only; empty when not logging).
    #[cfg(feature = "bot-debug")]
    log: Vec<ArbiterLogEntry>,
}

impl MovementArbiter {
    /// Open this tick's window at `now_ms`. Resets the request class to [`MoveClass::Idle`].
    pub fn begin(&mut self, now_ms: u64) {
        self.open = true;
        self.now_ms = now_ms;
        self.class = MoveClass::Idle;
        self.pending = None;
        self.applying = false;
        #[cfg(feature = "bot-debug")]
        {
            self.source = "";
            self.log.clear();
        }
    }

    /// Turn the decision log on or off. Off (the default) records nothing; switching it off also
    /// releases the buffer.
    #[cfg(feature = "bot-debug")]
    pub fn set_logging(&mut self, on: bool) {
        self.logging = on;
        if !on {
            self.log = Vec::new();
        }
    }

    /// Whether the decision log is being recorded.
    #[cfg(feature = "bot-debug")]
    #[must_use]
    pub const fn is_logging(&self) -> bool {
        self.logging
    }

    /// Name the requester of the movement ops issued from now on (a behaviour-tree node name, a tick
    /// phase); returns the previous one so the caller can restore it. Only the decision log reads it.
    #[cfg(feature = "bot-debug")]
    pub const fn set_source(&mut self, source: &'static str) -> &'static str {
        let prev = self.source;
        self.source = source;
        prev
    }

    /// The last window's decision log: every request offered, in order, with its outcome. Empty when
    /// logging is off. Read it after [`finish`](Self::finish).
    #[cfg(feature = "bot-debug")]
    #[must_use]
    pub fn log(&self) -> &[ArbiterLogEntry] {
        &self.log
    }

    /// Whether a window is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Set the class stamped on requests issued from now on; returns the previous class so the
    /// caller can restore it after the subtree it classified.
    pub const fn set_class(&mut self, class: MoveClass) -> MoveClass {
        let prev = self.class;
        self.class = class;
        prev
    }

    /// The class currently stamped on requests.
    #[must_use]
    pub const fn class(&self) -> MoveClass {
        self.class
    }

    /// Offer `goal` at the current class. Returns `true` when the arbiter buffered it (the caller
    /// must NOT apply it), `false` when it must pass through (no window open, or the arbiter is
    /// applying its own winner).
    pub fn request(&mut self, goal: MoveGoal) -> bool {
        if !self.open || self.applying {
            return false;
        }
        let request = MoveRequest {
            class: self.class,
            goal,
        };
        // Highest class wins; within a class the later request wins.
        if self.pending.is_none_or(|p| request.class >= p.class) {
            self.pending = Some(request);
        }
        #[cfg(feature = "bot-debug")]
        if self.logging {
            self.log.push(ArbiterLogEntry {
                request,
                source: self.source,
                outcome: ArbiterOutcome::Pending,
            });
        }
        true
    }

    /// Stamp the decision log once the window's `winner` and its `outcome` are known: the winner is
    /// the LAST request of the strongest class (the rule in [`request`](Self::request)); every
    /// other request was outranked by it or superseded within its class.
    #[cfg(feature = "bot-debug")]
    fn settle_log(&mut self, winner: MoveRequest, outcome: ArbiterOutcome) {
        if !self.logging {
            return;
        }
        let winner_at = self
            .log
            .iter()
            .rposition(|entry| entry.request.class == winner.class);
        for (i, entry) in self.log.iter_mut().enumerate() {
            entry.outcome = if Some(i) == winner_at {
                outcome
            } else if entry.request.class < winner.class {
                ArbiterOutcome::Outranked { by: winner.class }
            } else {
                ArbiterOutcome::Superseded
            };
        }
    }

    /// The best request buffered so far this tick (inspection / tests).
    #[must_use]
    pub const fn pending(&self) -> Option<MoveRequest> {
        self.pending
    }

    /// The goal last applied and its class (inspection / tests).
    #[must_use]
    pub fn committed(&self) -> Option<MoveRequest> {
        self.committed.map(|c| c.request)
    }

    /// Movement ops applied by the arbiter so far.
    #[must_use]
    pub const fn applied_count(&self) -> u64 {
        self.applied
    }

    /// Forget the committed goal — the bot's movement was reset from outside (map change,
    /// teleport), so the next request must be applied fresh.
    pub const fn reset(&mut self) {
        self.committed = None;
        self.pending = None;
        self.open = false;
        self.applying = false;
    }

    /// Close the window and decide. Returns the goal to apply now, or `None` when nothing was asked,
    /// the request is the goal already in effect, or the committed goal still holds against it.
    /// `is_moving` is the bot's live movement state: it tells "already doing this goal" (a no-op)
    /// from "the goal was dropped out from under us" (re-apply).
    pub fn finish(&mut self, is_moving: bool) -> Option<MoveGoal> {
        self.open = false;
        let request = self.pending.take()?;
        let now = self.now_ms;
        if let Some(committed) = self.committed.as_mut() {
            if committed.request.goal.same_as(&request.goal) {
                // Same goal. A stop is in effect while standing; a move while moving. Raise the
                // commitment's class if a stronger requester now owns it, but keep its timestamp.
                committed.request.class = committed.request.class.max(request.class);
                let in_effect = matches!(request.goal, MoveGoal::Stop) != is_moving;
                let refresh = matches!(request.goal, MoveGoal::MoveAvoiding { .. })
                    && now.saturating_sub(committed.refreshed_at_ms) >= AVOID_REFRESH_MS;
                if in_effect && refresh {
                    // Hand the same route to the world again (it re-plans or keeps it); the
                    // commitment's dwell clock is untouched.
                    committed.refreshed_at_ms = now;
                    #[cfg(feature = "bot-debug")]
                    self.settle_log(request, ArbiterOutcome::Applied);
                    self.applied += 1;
                    self.applying = true;
                    return Some(request.goal);
                }
                if in_effect {
                    #[cfg(feature = "bot-debug")]
                    self.settle_log(request, ArbiterOutcome::AlreadyInEffect);
                    return None;
                }
            } else if now.saturating_sub(committed.applied_at_ms) < MIN_DWELL_MS
                && request.class <= committed.request.class
            {
                // A different goal inside the dwell window, not strictly stronger: hold.
                #[cfg(feature = "bot-debug")]
                {
                    let held = ArbiterOutcome::HeldByCommitment {
                        held_by: committed.request.class,
                        held_for_ms: now.saturating_sub(committed.applied_at_ms),
                    };
                    self.settle_log(request, held);
                }
                return None;
            }
        }
        #[cfg(feature = "bot-debug")]
        self.settle_log(request, ArbiterOutcome::Applied);
        self.committed = Some(Committed {
            request,
            applied_at_ms: now,
            refreshed_at_ms: now,
        });
        self.applied += 1;
        self.applying = true;
        Some(request.goal)
    }

    /// The winner has been applied; ops pass through the arbiter again only inside a new window.
    pub const fn end_apply(&mut self) {
        self.applying = false;
    }
}

#[cfg(test)]
mod tests {
    #![cfg_attr(
        feature = "bot-debug",
        expect(
            clippy::indexing_slicing,
            reason = "assertions index logs of a known length"
        )
    )]
    use super::*;

    fn arbiter_at(now: u64) -> MovementArbiter {
        let mut a = MovementArbiter::default();
        a.begin(now);
        a
    }

    #[test]
    fn closed_window_passes_ops_through() {
        let mut a = MovementArbiter::default();
        assert!(!a.request(MoveGoal::Stop));
    }

    #[test]
    fn highest_class_wins_within_a_tick() {
        let mut a = arbiter_at(0);
        a.set_class(MoveClass::Combat);
        assert!(a.request(MoveGoal::Chase {
            target: 7,
            dist: 5.0,
            angle: 0.0,
        }));
        a.set_class(MoveClass::Follow);
        assert!(a.request(MoveGoal::Follow {
            target: 9,
            dist: 2.0,
            angle: 0.0,
        }));
        assert_eq!(
            a.finish(false),
            Some(MoveGoal::Chase {
                target: 7,
                dist: 5.0,
                angle: 0.0,
            })
        );
    }

    #[test]
    fn later_request_wins_within_a_class() {
        let mut a = arbiter_at(0);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::MoveTo {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
        a.request(MoveGoal::MoveTo {
            x: 10.0,
            y: 0.0,
            z: 0.0,
        });
        assert_eq!(
            a.finish(false),
            Some(MoveGoal::MoveTo {
                x: 10.0,
                y: 0.0,
                z: 0.0,
            })
        );
    }

    /// A route around mobs goes stale as the bot walks it: the world is handed it again every
    /// `AVOID_REFRESH_MS` (to re-plan once 20 yards are walked), never every tick.
    #[test]
    fn an_avoiding_move_in_effect_is_refreshed_once_a_second() {
        let goal = MoveGoal::MoveAvoiding {
            x: 100.0,
            y: 0.0,
            z: 0.0,
            except: 0,
        };
        let mut a = arbiter_at(0);
        a.request(goal);
        assert_eq!(a.finish(false), Some(goal));
        a.end_apply();
        a.begin(AVOID_REFRESH_MS / 2);
        a.request(goal);
        assert_eq!(a.finish(true), None, "not every tick");
        a.begin(AVOID_REFRESH_MS);
        a.request(goal);
        assert_eq!(a.finish(true), Some(goal), "re-handed to the world");
        a.end_apply();
        a.begin(AVOID_REFRESH_MS + 200);
        a.request(goal);
        assert_eq!(a.finish(true), None, "and then held again");
        // A plain point move in effect is never re-applied.
        let point = MoveGoal::MoveTo {
            x: 50.0,
            y: 0.0,
            z: 0.0,
        };
        let mut b = arbiter_at(0);
        b.request(point);
        assert!(b.finish(false).is_some());
        b.end_apply();
        b.begin(AVOID_REFRESH_MS * 5);
        b.request(point);
        assert_eq!(b.finish(true), None);
    }

    #[test]
    fn same_goal_while_moving_is_a_no_op() {
        let mut a = arbiter_at(0);
        a.request(MoveGoal::MoveTo {
            x: 10.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(a.finish(false).is_some());
        a.end_apply();
        a.begin(5_000);
        a.request(MoveGoal::MoveTo {
            x: 10.5,
            y: 0.5,
            z: 0.0,
        });
        assert_eq!(a.finish(true), None);
        // ...but re-applied when the bot was stopped from outside.
        a.begin(5_100);
        a.request(MoveGoal::MoveTo {
            x: 10.5,
            y: 0.5,
            z: 0.0,
        });
        assert!(a.finish(false).is_some());
    }

    #[test]
    fn commitment_holds_against_an_equal_class_inside_the_dwell() {
        let mut a = arbiter_at(0);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::MoveTo {
            x: 10.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(a.finish(false).is_some());
        a.end_apply();
        a.begin(MIN_DWELL_MS - 1);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::Chase {
            target: 1,
            dist: 5.0,
            angle: 0.0,
        });
        assert_eq!(a.finish(true), None);
        a.begin(MIN_DWELL_MS);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::Chase {
            target: 1,
            dist: 5.0,
            angle: 0.0,
        });
        assert!(a.finish(true).is_some());
    }

    #[test]
    fn strictly_higher_class_preempts_inside_the_dwell() {
        let mut a = arbiter_at(0);
        a.set_class(MoveClass::Follow);
        a.request(MoveGoal::Follow {
            target: 9,
            dist: 2.0,
            angle: 0.0,
        });
        assert!(a.finish(false).is_some());
        a.end_apply();
        a.begin(10);
        a.set_class(MoveClass::Flee);
        a.request(MoveGoal::MoveTo {
            x: 30.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(a.finish(true).is_some());
        // ...and the lower class cannot take it back inside the dwell.
        a.end_apply();
        a.begin(20);
        a.set_class(MoveClass::Follow);
        a.request(MoveGoal::Follow {
            target: 9,
            dist: 2.0,
            angle: 0.0,
        });
        assert_eq!(a.finish(true), None);
    }

    /// The decision log records every request of the window with its requester, and stamps the
    /// winner applied, a weaker class outranked, and an earlier request of the winning class
    /// superseded.
    #[cfg(feature = "bot-debug")]
    #[test]
    fn the_log_records_the_winner_and_why_the_rest_were_dropped() {
        let mut a = MovementArbiter::default();
        a.set_logging(true);
        a.begin(0);
        a.set_class(MoveClass::Follow);
        a.set_source("Follow");
        a.request(MoveGoal::Follow {
            target: 9,
            dist: 2.0,
            angle: 0.0,
        });
        a.set_class(MoveClass::Combat);
        a.set_source("CloseToTarget");
        a.request(MoveGoal::Chase {
            target: 7,
            dist: 5.0,
            angle: 0.0,
        });
        a.set_source("KiteFromTarget");
        a.request(MoveGoal::MoveTo {
            x: 3.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(a.finish(false).is_some());
        let log = a.log();
        assert_eq!(log.len(), 3);
        assert_eq!(log[0].source, "Follow");
        assert_eq!(
            log[0].outcome,
            ArbiterOutcome::Outranked {
                by: MoveClass::Combat
            }
        );
        assert_eq!(log[1].source, "CloseToTarget");
        assert_eq!(log[1].outcome, ArbiterOutcome::Superseded);
        assert_eq!(log[2].source, "KiteFromTarget");
        assert_eq!(log[2].outcome, ArbiterOutcome::Applied);
    }

    /// A winner the commitment holds off is logged as held (with the holding class and its age),
    /// and a re-request of the goal in effect as already in effect — neither is applied.
    #[cfg(feature = "bot-debug")]
    #[test]
    fn the_log_names_a_held_winner_and_a_no_op_winner() {
        let mut a = MovementArbiter::default();
        a.set_logging(true);
        a.begin(0);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::MoveTo {
            x: 10.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(a.finish(false).is_some());
        a.end_apply();

        a.begin(400);
        a.set_class(MoveClass::Follow);
        a.request(MoveGoal::Follow {
            target: 9,
            dist: 2.0,
            angle: 0.0,
        });
        assert_eq!(a.finish(true), None);
        assert_eq!(
            a.log()[0].outcome,
            ArbiterOutcome::HeldByCommitment {
                held_by: MoveClass::Combat,
                held_for_ms: 400,
            }
        );

        a.begin(500);
        a.set_class(MoveClass::Combat);
        a.request(MoveGoal::MoveTo {
            x: 10.5,
            y: 0.0,
            z: 0.0,
        });
        assert_eq!(a.finish(true), None);
        assert_eq!(a.log()[0].outcome, ArbiterOutcome::AlreadyInEffect);
    }

    /// Off (the default), nothing is recorded.
    #[cfg(feature = "bot-debug")]
    #[test]
    fn the_log_is_empty_when_not_logging() {
        let mut a = arbiter_at(0);
        a.request(MoveGoal::Stop);
        assert!(a.finish(false).is_some());
        assert!(a.log().is_empty());
    }

    #[test]
    fn follow_offset_tolerance_wraps_the_angle() {
        let a = MoveGoal::Follow {
            target: 1,
            dist: 2.0,
            angle: core::f32::consts::PI - 0.1,
        };
        let b = MoveGoal::Follow {
            target: 1,
            dist: 2.5,
            angle: -core::f32::consts::PI + 0.1,
        };
        assert!(a.same_as(&b));
    }
}
