//! The closed-form free-fall arithmetic the movement layer shares: how long a drop of a given
//! height takes, and how far a body has fallen after a given time. Both are pure functions of the
//! client's own gravity/terminal-velocity constants, so a server-driven fall lands at the same
//! instant the client's animation does.
//!
//! upstream: `classic/src/game/Movement/util.cpp` [`Movement::computeFallTime`,
//! `Movement::computeFallElevation`].

/// Gravity in yards/second². The upstream literal is `19.29110527038574f`; `19.291_105` is the same
/// `f32` bit pattern (`0x419A542F`), just written to the precision the type can hold.
/// upstream: `Movement::gravity`.
const GRAVITY: f32 = 19.291_105;

/// The fall speed cap in yards/second — a body never falls faster than this. upstream:
/// `Movement::terminalVelocity`.
const TERMINAL_VELOCITY: f32 = 60.148_003;

/// The (much lower) speed cap while Safe Fall is active. upstream:
/// `Movement::terminalSavefallVelocity`.
const TERMINAL_SAFEFALL_VELOCITY: f32 = 7.0;

/// The distance covered while accelerating from rest to [`TERMINAL_VELOCITY`]. upstream:
/// `Movement::terminal_length`.
const TERMINAL_LENGTH: f32 = TERMINAL_VELOCITY * TERMINAL_VELOCITY / (2.0 * GRAVITY);

/// The Safe Fall counterpart of [`TERMINAL_LENGTH`]. upstream:
/// `Movement::terminal_savefall_length`.
const TERMINAL_SAFEFALL_LENGTH: f32 =
    TERMINAL_SAFEFALL_VELOCITY * TERMINAL_SAFEFALL_VELOCITY / (2.0 * GRAVITY);

/// How long the acceleration phase lasts — the time needed to reach [`TERMINAL_VELOCITY`].
/// upstream: `Movement::terminalFallTime`.
const TERMINAL_FALL_TIME: f32 = TERMINAL_VELOCITY / GRAVITY;

/// How long (seconds) it takes to fall `path_length` yards from rest.
///
/// **This is NOT `distance / velocity`.** Short drops are entirely inside the acceleration phase and
/// take `sqrt(2·h/g)`; only once the body has covered [`TERMINAL_LENGTH`] does it cap out and cover
/// the remainder linearly. Using a flat velocity would make every short drop far too slow and every
/// long one too fast, and the client — which runs this exact curve — would visibly disagree.
///
/// `is_safe_fall` selects the Safe Fall (rogue) constants. A negative length is no fall at all.
///
/// upstream: `classic/src/game/Movement/util.cpp` [`Movement::computeFallTime`]
#[must_use]
pub fn compute_fall_time(path_length: f32, is_safe_fall: bool) -> f32 {
    if path_length < 0.0 {
        return 0.0;
    }
    let (terminal_length, terminal_velocity, terminal_time) = if is_safe_fall {
        (
            TERMINAL_SAFEFALL_LENGTH,
            TERMINAL_SAFEFALL_VELOCITY,
            // upstream writes the safe-fall branch's constant term as
            // `terminalSavefallVelocity / gravity`, NOT as `terminalFallTime`.
            TERMINAL_SAFEFALL_VELOCITY / GRAVITY,
        )
    } else {
        (TERMINAL_LENGTH, TERMINAL_VELOCITY, TERMINAL_FALL_TIME)
    };
    if path_length >= terminal_length {
        (path_length - terminal_length) / terminal_velocity + terminal_time
    } else {
        (2.0 * path_length / GRAVITY).sqrt()
    }
}

/// How far (yards) a body dropped from rest has fallen after `t_passed` seconds — the inverse of
/// [`compute_fall_time`]: quadratic while accelerating, linear once terminal velocity is reached.
///
/// upstream: `classic/src/game/Movement/util.cpp` [`Movement::computeFallElevation`] (the
/// single-argument, dropped-from-rest overload — the one `MoveSpline::computeFallElevation` calls)
#[must_use]
pub fn compute_fall_elevation(t_passed: f32) -> f32 {
    if t_passed > TERMINAL_FALL_TIME {
        // upstream's "simplified view": the acceleration phase covered exactly `terminal_length`.
        TERMINAL_VELOCITY * (t_passed - TERMINAL_FALL_TIME) + TERMINAL_LENGTH
    } else {
        t_passed * t_passed * GRAVITY * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GRAVITY, TERMINAL_FALL_TIME, TERMINAL_LENGTH, TERMINAL_SAFEFALL_LENGTH,
        TERMINAL_SAFEFALL_VELOCITY, TERMINAL_VELOCITY, compute_fall_elevation, compute_fall_time,
    };

    /// PIN. The fall timing is upstream's piecewise closed form, NOT `distance / velocity`. Below
    /// [`TERMINAL_LENGTH`] (93.76 yd) the whole drop is acceleration — `sqrt(2h/g)` — and only above
    /// it does the terminal-velocity linear tail take over. A flat `h / terminalVelocity` answers
    /// 0.083 s for a 5 yd drop where the real curve takes 0.72 s: nearly an order of magnitude.
    ///
    /// upstream: classic/src/game/Movement/util.cpp `Movement::computeFallTime`
    #[test]
    fn compute_fall_time_matches_upstreams_formula_at_several_elevations() {
        // Arrange: elevations either side of the terminal-length knee (93.7626 yd).
        for &height in &[0.5_f32, 5.0, 25.0, 93.0, TERMINAL_LENGTH, 200.0, 1000.0] {
            // Act
            let got = compute_fall_time(height, false);

            // Assert: the branch upstream would have taken, computed independently here.
            let want = if height >= TERMINAL_LENGTH {
                (height - TERMINAL_LENGTH) / TERMINAL_VELOCITY + TERMINAL_FALL_TIME
            } else {
                (2.0 * height / GRAVITY).sqrt()
            };
            assert!(
                (got - want).abs() < 1e-4,
                "h={height}: got {got}, want {want}"
            );
            // And it is nowhere near the naive distance/velocity answer for a short drop.
            if height < TERMINAL_LENGTH {
                assert!(
                    got > height / TERMINAL_VELOCITY * 1.5,
                    "h={height}: the acceleration branch must be far slower than h/terminalVelocity"
                );
            }
        }

        // Spot values, so a refactor that silently swaps the constants is caught.
        assert!(
            (compute_fall_time(5.0, false) - 0.719_981_7).abs() < 1e-5,
            "5 yd falls in ~0.72 s, got {}",
            compute_fall_time(5.0, false)
        );
        assert!(
            (compute_fall_time(200.0, false) - 4.884_088).abs() < 1e-4,
            "200 yd: 93.77 yd of acceleration (3.118 s) then 106.23 yd at 60.148 yd/s, got {}",
            compute_fall_time(200.0, false)
        );
        // A negative "drop" is no fall.
        assert!(compute_fall_time(-3.0, false).abs() < f32::EPSILON);
    }

    /// PIN. Safe Fall swaps in its own (much smaller) terminal length/velocity, and its constant
    /// term is `terminalSavefallVelocity / gravity` — not the unsafe `terminalFallTime`. A rogue
    /// therefore falls the same 200 yd in ~28 s, not ~4.9 s.
    ///
    /// upstream: classic/src/game/Movement/util.cpp `Movement::computeFallTime` (the `isSafeFall` arm)
    #[test]
    fn compute_fall_time_uses_the_safe_fall_constants_when_asked() {
        // Arrange / Act
        let safe = compute_fall_time(200.0, true);
        let unsafe_fall = compute_fall_time(200.0, false);

        // Assert
        let want = (200.0 - TERMINAL_SAFEFALL_LENGTH) / TERMINAL_SAFEFALL_VELOCITY
            + TERMINAL_SAFEFALL_VELOCITY / GRAVITY;
        assert!((safe - want).abs() < 1e-3, "got {safe}, want {want}");
        assert!(
            (safe - 28.752_86).abs() < 1e-3,
            "200 yd under Safe Fall takes ~28.75 s, got {safe}"
        );
        assert!(
            safe > unsafe_fall * 5.0,
            "safe fall is far slower: {safe} vs {unsafe_fall}"
        );
        // Below the (1.27 yd) safe terminal length both arms share the same acceleration branch.
        assert!((compute_fall_time(1.0, true) - compute_fall_time(1.0, false)).abs() < 1e-6);
    }

    /// PIN. `computeFallTime` and `computeFallElevation` are inverses: a body that has fallen for
    /// exactly the computed time has covered exactly the requested elevation. This is what keeps a
    /// falling spline's cursor landing ON the ground at the instant its duration expires.
    ///
    /// upstream: classic/src/game/Movement/util.cpp
    #[test]
    fn fall_elevation_inverts_fall_time() {
        for &height in &[0.5_f32, 5.0, 25.0, 93.0, 200.0, 1000.0] {
            let t = compute_fall_time(height, false);
            let covered = compute_fall_elevation(t);
            assert!(
                (covered - height).abs() < 1e-2,
                "h={height}: fell {covered} in {t}s"
            );
        }
    }
}
