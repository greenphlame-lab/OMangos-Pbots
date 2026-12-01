//! Every policy decision this plugin makes, as pure functions over an optional [`Aura`].
//!
//! Nothing here touches a host import, so the whole rule set is unit-testable on the host target —
//! which is the point of keeping `lib.rs` a thin wiring layer.
//!
//! # `None` means the plugin does nothing
//!
//! A character with **no Aura** is played exactly as the realm is configured: the hooks receive each
//! amount with the server's own `Rate.*` already applied, and every function here hands `None` straight
//! back. Not "an Aura that happens to multiply by one" — there is no such Aura, and the type says so, so
//! no code path can accidentally treat the ordinary case as a special one.
//!
//! # How a character gets locked in
//!
//! A gossip menu is not modal — the player can press Escape — so the lock-in cannot depend on them
//! answering it. Two things close the choice, whichever happens first:
//!
//! 1. **Choosing.** The confirm page writes the record, and that is that.
//! 2. **Earning anything at all.** The first non-zero reward settles the character with **no Aura** —
//!    the realm's own rates, forever.
//!
//! An unchosen character already plays at the realm's rates in the meantime, so nothing is withheld and
//! the window costs them nothing when it closes. That is what stops the free re-roll: you cannot level
//! to 20 at no risk and *then* take a faster pace, because your first point of experience already
//! settled it.

use crate::record::Aura;

/// What the XP Boost Aura multiplies its rewards by, unless an operator configures otherwise.
///
/// A rate, not an integer count: `1.0` changes nothing, `2.0` doubles, `0.3` leaves 30%. An
/// integer-only rate would rule out every value between 1 and 2, which is most of the interesting ones.
///
/// Double is the default because it is the mildest rate that is still worth choosing an Aura for: it
/// halves the grind without making the levels it skips meaningless. An operator who wants a steeper
/// realm sets the rate; nobody has to un-set an aggressive default.
pub const DEFAULT_BOOST_RATE: f64 = 2.0;

/// The amount to actually grant, given the character's Aura.
///
/// `amount` is what the server would have granted anyway — the hook receives it with the realm's own
/// `Rate.*` config already applied. So **`None` is a no-op**: it hands `amount` straight back, and the
/// character gets whatever rates the operator configured, whatever those are.
///
/// It follows that the Boosted Aura multiplies *on top of the realm's rates*, not on top of retail
/// vanilla: on a realm running `Rate.XP.Kill = 2`, a Boosted character at the default rate earns 4×
/// vanilla, not 2×. That is the intended reading — "twice what everyone else *here* gets".
///
/// **Every reward category the plugin is handed scales by the same rate**, and there is deliberately no
/// per-category exception. One rate over everything is the only version a player can predict without
/// reading the source: an Aura that doubled kill experience but left weapon skill, reputation and gold
/// alone still felt like the old grind, because a level is not the only thing a character is waiting on.
///
/// `rate` is the operator's configured value, passed in rather than read here so this stays a pure
/// function of its inputs and the whole matrix stays testable.
#[must_use]
pub fn reward_amount(aura: Option<Aura>, amount: u32, rate: f64) -> u32 {
    match aura {
        Some(Aura::Boosted) => scale(amount, rate),
        // `None` because the plugin does nothing for an ordinary character, and `Unknown` because a
        // character on an Aura this build does not understand should still be playable at the realm's
        // own rates rather than at a guess.
        _ => amount,
    }
}

/// The reputation delta to actually apply.
///
/// Reputation is the one reward that can be **negative** — an Argent Dawn turn-in costs you Scourge
/// standing, and killing the wrong faction's guards costs you theirs. Only a gain scales: multiplying a
/// loss would turn a chosen speed-up into a punishment, and a player who picked "faster" would find
/// themselves hated twice as fast as everyone else.
#[must_use]
pub fn reputation_delta(aura: Option<Aura>, delta: i32, rate: f64) -> i32 {
    if delta <= 0 {
        return delta;
    }
    let scaled = reward_amount(aura, delta.unsigned_abs(), rate);
    // A scaled gain can exceed `i32::MAX` at an absurd rate; saturating is the only sane answer, and
    // `i32::MAX` standing is already far past exalted with every faction in the game.
    i32::try_from(scaled).unwrap_or(i32::MAX)
}

/// Scales `amount` by `rate`, rounded, clamped, and never negative.
///
/// Rounded rather than truncated so a rate below 1 does not quietly become zero for every small reward —
/// `0.3` of a 1-point skill-up should sometimes be a point, not always nothing. Clamped at both ends
/// because a plugin returning a wrapped or negative amount would be worse than one returning a bounded
/// wrong answer, and no honest reward comes near `u32::MAX`.
#[must_use]
pub fn scale(amount: u32, rate: f64) -> u32 {
    if !rate.is_finite() || rate <= 0.0 {
        return 0;
    }
    let scaled = f64::from(amount) * rate;
    if scaled >= f64::from(u32::MAX) {
        return u32::MAX;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded to [0, u32::MAX] immediately above"
    )]
    let rounded = scaled.round() as u32;
    rounded
}

/// Whether a first earn settles this character, and with what.
///
/// `Some(None)` — "settle them, with no Aura" — only for a character who has chosen nothing and is
/// actually earning something. A zero reward is not an earn, so a kill that awards no experience (a grey
/// mob, a capped character) does not silently spend the choice.
#[must_use]
pub fn lock_on_earn(claimed: bool, amount: u32) -> Option<Option<Aura>> {
    (!claimed && amount > 0).then_some(None)
}

/// The security tier a `.ruleset` sub-verb that changes state requires (3 = administrator).
///
/// A plugin's chat verbs are routed **before** the core command table and are therefore not tier-gated
/// by it, so this plugin has to check the tier itself — otherwise any level-1 character could set their
/// own Aura.
pub const GM_TIER: u8 = 3;

/// Whether `gm_level` may run a state-changing `.ruleset` sub-verb.
#[must_use]
pub const fn may_administer(gm_level: u8) -> bool {
    gm_level >= GM_TIER
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Aura against a reward, including the ordinary no-Aura case. One rate over every category is
    /// the specification, so what this asserts is that only the Aura changes the answer.
    #[test]
    fn only_the_xp_boost_aura_changes_a_reward() {
        const BASE: u32 = 100;
        // Deliberately not `DEFAULT_BOOST_RATE`: tying the expectations to the default made re-tuning
        // the default look like a regression, and an expectation computed from the rate asserts nothing.
        const M: f64 = 3.0;
        let matrix = [
            // No Aura: the realm's own rate, untouched. This is the row the whole design rests on — the
            // plugin does nothing for an ordinary character.
            (None, BASE),
            (Some(Aura::Boosted), 300),
            // An Aura this build does not know still plays at the realm's rates.
            (Some(Aura::Unknown), BASE),
        ];
        for (aura, expected) in matrix {
            assert_eq!(
                reward_amount(aura, BASE, M),
                expected,
                "{}",
                crate::record::aura_label(aura),
            );
        }
    }

    /// No Aura is the identity for every amount, including the extremes. This is the property the
    /// plugin's whole "does nothing" claim rests on.
    #[test]
    fn no_aura_is_the_identity_for_every_amount() {
        for amount in [0, 1, 7, 137, 100_000, u32::MAX] {
            assert_eq!(
                reward_amount(None, amount, DEFAULT_BOOST_RATE),
                amount,
                "{amount}",
            );
        }
    }

    /// Boosted multiplies whatever it is handed, which is the realm's already-rated amount — so it
    /// composes with the operator's config rather than replacing it. On a realm at `Rate.XP.Kill = 2` the
    /// core hands us 200 for a 100-XP mob, and a Boosted character on the default rate gets 400.
    #[test]
    fn boosted_multiplies_the_realms_rate_rather_than_replacing_it() {
        let after_realm_rate = 200;
        assert_eq!(
            reward_amount(Some(Aura::Boosted), after_realm_rate, DEFAULT_BOOST_RATE),
            400,
        );
        assert_eq!(
            reward_amount(None, after_realm_rate, DEFAULT_BOOST_RATE),
            after_realm_rate,
            "and no Aura leaves the realm's own doubling exactly as it found it",
        );
    }

    /// The shipped default, asserted on purpose: it is the rate every realm runs at until an operator
    /// changes it, and the menu describes the Aura without naming a number — so a drifting default
    /// would change what players actually get with nothing on screen contradicting it.
    #[test]
    fn the_default_rate_is_double() {
        assert!(
            (DEFAULT_BOOST_RATE - 2.0).abs() < f64::EPSILON,
            "the XP Boost default is 2.0 (double), not {DEFAULT_BOOST_RATE}",
        );
    }

    /// An operator's rate is what Boosted uses, so `xp_boost.rate = 5` really means five times.
    #[test]
    fn boosted_uses_the_operators_rate() {
        assert_eq!(reward_amount(Some(Aura::Boosted), 100, 5.0), 500);
        assert_eq!(
            reward_amount(Some(Aura::Boosted), 100, 1.0),
            100,
            "a rate of 1 makes Boosted equivalent to no Aura, which is a legitimate config",
        );
        assert_eq!(
            reward_amount(None, 100, 5.0),
            100,
            "and it never touches an ordinary character",
        );
    }

    /// Multiplying cannot wrap.
    #[test]
    fn an_absurd_reward_clamps_instead_of_wrapping() {
        assert_eq!(reward_amount(Some(Aura::Boosted), u32::MAX, 3.0), u32::MAX);
    }

    /// A zero reward stays zero whatever the Aura — nothing invents a reward.
    #[test]
    fn a_zero_reward_stays_zero() {
        for aura in [None, Some(Aura::Boosted), Some(Aura::Unknown)] {
            assert_eq!(reward_amount(aura, 0, DEFAULT_BOOST_RATE), 0);
        }
    }

    /// A reputation **gain** scales like every other reward.
    #[test]
    fn a_reputation_gain_scales() {
        assert_eq!(reputation_delta(Some(Aura::Boosted), 250, 2.0), 500);
        assert_eq!(
            reputation_delta(None, 250, 2.0),
            250,
            "and an ordinary character earns standing at the realm's own rate",
        );
    }

    /// A reputation **loss** never scales. This is the one place a multiplier could turn a chosen
    /// speed-up into a punishment: an Argent Dawn turn-in costs Scourge standing, and a Boosted
    /// character must not lose it twice as fast as everyone else.
    #[test]
    fn a_reputation_loss_is_never_multiplied() {
        for aura in [None, Some(Aura::Boosted), Some(Aura::Unknown)] {
            assert_eq!(
                reputation_delta(aura, -250, 2.0),
                -250,
                "{}",
                crate::record::aura_label(aura),
            );
        }
        assert_eq!(
            reputation_delta(Some(Aura::Boosted), 0, 2.0),
            0,
            "and nothing at all stays nothing",
        );
    }

    /// A scaled gain saturates rather than wrapping into a loss, which is the failure that would
    /// actually be visible in game.
    #[test]
    fn an_absurd_reputation_gain_saturates_instead_of_going_negative() {
        assert_eq!(
            reputation_delta(Some(Aura::Boosted), i32::MAX, 4.0),
            i32::MAX,
        );
    }

    /// The first real earn settles an unchosen character with **no Aura** — the realm's own rates.
    #[test]
    fn the_first_earn_settles_an_unchosen_character_with_no_aura() {
        assert_eq!(lock_on_earn(false, 1), Some(None));
        assert_eq!(lock_on_earn(false, 5000), Some(None));
    }

    /// A zero reward is not an earn, so a grey-mob kill or a capped character does not silently spend the
    /// choice. This is what keeps the window from closing by accident.
    #[test]
    fn a_zero_reward_does_not_close_the_choice() {
        assert_eq!(lock_on_earn(false, 0), None);
    }

    /// A character who has already settled is never re-settled, so earning cannot overwrite a deliberate
    /// choice.
    #[test]
    fn earning_never_overwrites_a_choice_already_made() {
        assert_eq!(lock_on_earn(true, 500), None);
        assert_eq!(lock_on_earn(true, 0), None);
    }

    /// Only administrators may change a character's state.
    #[test]
    fn state_changing_verbs_need_the_administrator_tier() {
        assert!(!may_administer(0), "a plain player");
        assert!(!may_administer(1), "a moderator");
        assert!(!may_administer(2), "a game master");
        assert!(may_administer(3), "an administrator");
        assert!(may_administer(4), "and above");
    }
}
