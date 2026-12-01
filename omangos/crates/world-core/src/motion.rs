//! Faithful server-side movement: the `MoveSpline` + `MotionMaster` framework ported from CMaNGOS,
//! replacing the bespoke `BotMove` bot shim and the `creature_move_point` server-snap so creatures
//! and bots share one battle-tested locomotion path (the client and server interpolate the same
//! spline, killing the restart/rubber-band glitches). See ADR 0011 for the diagnosis and staging.
//!
//! So far: the [`spline`] core (S1), the [`move_spline`] time cursor (S2), and the
//! [`motion_master`] generator stack (the per-unit arbiter; ADR 0011 S4 foundation). The
//! point/follow generators live in `motion_master`; chase/flee/waypoint land in subsequent stages.
//!
//! upstream: `classic/src/game/Movement/*` + `classic/src/game/MotionGenerators/*`.

pub mod motion_master;
pub mod move_spline;
pub mod spline;
pub mod util;
