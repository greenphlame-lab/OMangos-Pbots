//! `AOE_LEEWAY` — the two yards every spell radius gains while its caster is running.
//!
//! The reference computes a cast's radius in exactly one place, [`Spell::GetSpellRangeAndRadius`],
//! and the last thing that function does before its per-spell overrides is widen the answer:
//!
//! ```text
//! // AOE leeway - 2f when caster is moving
//! if (radius != 50000.f && m_caster && m_caster->IsMoving() && !m_caster->IsWalking())
//!     radius += AOE_LEEWAY;
//! ```
//!
//! It is latency compensation, not a game rule. A moving unit's authoritative position on the
//! server trails the position its own client is drawing, by roughly one packet interval of travel;
//! two yards is the reference's allowance for that at run speed. **Walking is excluded because
//! walk speed is small enough that the drift is not worth compensating** — and, just as importantly,
//! because a walking creature is a patrolling creature, and handing every patroller a permanently
//! wider aura is not what the allowance is for. `IsMoving()` and `IsWalking()` are two independent
//! reads of the same `m_movementInfo`, so "walking" here means the `MOVEFLAG_WALK_MODE` bit, not
//! "moving slowly": a rooted-but-walk-flagged unit is neither.
//!
//! **Which caster.** The gate reads `m_caster` — the unit performing the cast — where the
//! `SPELLMOD_RADIUS` application two lines above reads `GetAffectiveCaster()->GetSpellModOwner()`.
//! The two differ for a totem or a pet: a running shaman's talents still widen his totem's aura
//! (the mod owner is the shaman), but his running does *not* (the caster is the stationary totem).
//! Every call site here therefore passes the casting unit, never [`MapState::controlling_player`].
//!
//! **Which radii.** Only the ones that come out of `GetSpellRangeAndRadius`, which is to say only
//! the ones `Spell::SetTargetMap` uses to pick targets. The radii read straight from
//! `SpellRadius.dbc` elsewhere — `AreaAura::AreaAura` (`SpellAuras.cpp:307`),
//! `Spell::EffectPersistentAA` (`SpellEffects.cpp:2051`), `Spell::EffectSummonWild`,
//! `Spell::EffectLeapForward` — call `GetSpellRadius` directly and never see the leeway. Adding it
//! to a persistent Blizzard's dynobject or to a party aura's re-collection radius would be wrong.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7557-7559) over
//! classic/src/game/Entities/ObjectDefines.h `AOE_LEEWAY` (:28)

/// The allowance itself: two yards.
/// upstream: classic/src/game/Entities/ObjectDefines.h `AOE_LEEWAY` (:28)
const AOE_LEEWAY: f32 = 2.0;

/// The "no range limit" sentinel a `SpellRange`/`SpellRadius` row carries, and the value the gate
/// refuses to widen — a 50,000-yard radius is bad data standing in for "everything", and nudging it
/// to 50,002 only breaks the equality tests downstream readers use to recognise it.
/// upstream: the `radius != 50000.f` half of the gate (`Spell.cpp:7558`)
const NO_RANGE_LIMIT: f32 = 50_000.0;

/// Whether a radius is one of the ones `Spell::GetSpellRangeAndRadius` computes — and so takes the
/// moving-caster leeway — or one an effect handler read straight out of `SpellRadius.dbc`, which
/// never does.
///
/// Named rather than passed as a bare `bool` because the two callers of
/// [`MapState::modded_effect_radius`](super::MapState) sit on opposite sides of exactly this
/// distinction and nothing else: one is `Spell::SetTargetMap`'s target-picking radius, the other is
/// `AreaAura::AreaAura` / `Spell::EffectPersistentAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AoeLeeway {
    /// The radius came out of `Spell::GetSpellRangeAndRadius`: the tail applies.
    Applies,
    /// The radius came from a direct `GetSpellRadius` call: it does not.
    Skipped,
}

/// `radius`, widened by [`AOE_LEEWAY`] when `caster_running` — the reference's
/// `IsMoving() && !IsWalking()` — and left alone otherwise.
///
/// The sentinel test is `>=` rather than the reference's `!=`. That is this port's existing spelling
/// of the same comparison everywhere else it handles the sentinel (see `caster_relative_dest`'s
/// `base >= NO_RANGE_LIMIT` and `script_target_gameobjects`'), it keeps the workspace's
/// `float_cmp_const` lint satisfied, and the two forms can only disagree for a radius *strictly
/// above* 50,000 — which needs a percent `SPELLMOD_RADIUS` riding a sentinel row, and no 1.12 spell
/// pairs the two (the eight sentinel-radius area spells are all creature abilities with no talent
/// affecting them).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7557-7559)
pub(crate) fn with_aoe_leeway(radius: f32, caster_running: bool) -> f32 {
    if caster_running && radius < NO_RANGE_LIMIT {
        radius + AOE_LEEWAY
    } else {
        radius
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The constant and the gate, arm by arm against the reference's one-line condition.
    #[test]
    fn a_running_caster_gains_exactly_two_yards() {
        assert!(
            (with_aoe_leeway(10.0, true) - 12.0).abs() < f32::EPSILON,
            "a running caster's 10 yd radius is 12"
        );
        assert!(
            (with_aoe_leeway(10.0, false) - 10.0).abs() < f32::EPSILON,
            "a caster that is not running keeps its radius untouched"
        );
    }

    /// A zero radius is still widened: the gate has no lower bound, and `TARGET_LOCATION_UNIT_MINION_POSITION`
    /// slots (361 of them in the 1.12 data) resolve at radius 0, so a moving summoner really does
    /// place its minion two yards to its left rather than on its own feet.
    #[test]
    fn a_zero_radius_is_widened_too() {
        assert!(
            (with_aoe_leeway(0.0, true) - 2.0).abs() < f32::EPSILON,
            "the gate has no lower bound — zero becomes two"
        );
    }

    /// The sentinel is exempt. Bad data meaning "no limit" must come out the far side still
    /// recognisable as the sentinel.
    #[test]
    fn the_no_range_limit_sentinel_is_never_widened() {
        assert!(
            (with_aoe_leeway(NO_RANGE_LIMIT, true) - NO_RANGE_LIMIT).abs() < f32::EPSILON,
            "50,000 is the no-limit sentinel, not a radius"
        );
        // And a hair under it is an ordinary radius, so the exemption is an equality-shaped test
        // rather than a ceiling on how wide a radius may get.
        assert!(
            (with_aoe_leeway(49_999.0, true) - 50_001.0).abs() < f32::EPSILON,
            "only the sentinel itself is exempt"
        );
    }
}
