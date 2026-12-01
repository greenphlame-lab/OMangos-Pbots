//! Building trees: the [`BehaviorLeaf`] plugin leaf and the `Bt` constructors (`not`, `throttle`,
//! `when`, `or_else`, `move_class`, the aura helpers).

use super::{AuraKey, AuraPred, AuraUnit, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::engine::throttles::ThrottleKey;
use playerbot_world::{SpellId, World};

/// Plugin leaf for instance-specific behavior.
///
/// Holds a handler fn plus lightweight metadata. Declared as a
/// top-level `const` in the instance module that owns the behavior,
/// then referenced from that module's `zone_wide_bt()` or per-phase
/// tree via [`Bt::Custom`]. Keeping this as a struct (rather than a
/// bare fn pointer tuple) lets new per-leaf metadata — display text,
/// priority hints, cooldown tags — be added without touching every
/// call site.
///
/// # Fields
/// - `label`: internal debug / trace identifier (e.g.
///   `"bwl_disarm_device"`). Never shown to players.
/// - `handler`: the tick function. Receives the current
///   [`TickContext`] and returns a [`BtResult`].
/// - `display_text`: optional user-facing status string (e.g.
///   `"Disarming Suppression Device"`). Currently stored only;
///   consumers (chat status, debug overlay) can read it via the
///   public field.
pub struct BehaviorLeaf<W: World + 'static> {
    pub label: &'static str,
    pub handler: fn(&mut TickContext<'_, W>) -> BtResult,
    pub display_text: Option<&'static str>,
}

impl<W: World + 'static> Clone for BehaviorLeaf<W> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<W: World + 'static> Copy for BehaviorLeaf<W> {}

/// The leaf's label and display text — never the handler's address, which is not stable across
/// builds (the tree-equivalence goldens render through this).
#[cfg(test)]
impl<W: World + 'static> std::fmt::Debug for BehaviorLeaf<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BehaviorLeaf")
            .field("label", &self.label)
            .field("display_text", &self.display_text)
            .finish_non_exhaustive()
    }
}

impl<W: World + 'static> Bt<W> {
    #[expect(clippy::should_implement_trait)]
    #[must_use]
    pub fn not(self) -> Self {
        Bt::Not(Box::new(self))
    }

    /// Stamp every movement op `child` issues as `class` for the per-tick movement arbiter (see
    /// [`Bt::MoveClass`]).
    #[must_use]
    pub fn move_class(class: playerbot_world::MoveClass, child: Self) -> Self {
        Bt::MoveClass(class, Box::new(child))
    }

    /// Build a throttle node. The caller's source location is captured via
    /// `#[track_caller]` and used as the state key on the bot — each unique
    /// `throttle()` call site becomes an independent throttle slot.
    #[track_caller]
    #[must_use]
    pub fn throttle(interval_ms: u64, child: Self) -> Self {
        let loc = std::panic::Location::caller();
        Bt::Throttle {
            key: ThrottleKey {
                file: loc.file(),
                line: loc.line(),
            },
            interval_ms,
            child: Box::new(child),
        }
    }

    /// Run `self` only when `guard` succeeds. Equivalent to `Seq(vec![guard, self])`.
    ///
    /// Reads top-down: `CastOnSelf(ICE_BLOCK).when(Cmp(SelfHealthPct, Below(20)))`.
    #[must_use]
    pub fn when(self, guard: Bt<W>) -> Bt<W> {
        Bt::Seq(vec![guard, self])
    }

    /// Try `self`; if it fails, fall back to `fallback`. Equivalent to `Sel(vec![self, fallback])`.
    #[must_use]
    pub fn or_else(self, fallback: Bt<W>) -> Bt<W> {
        Bt::Sel(vec![self, fallback])
    }

    // ── Aura helper constructors ────────────────────────────────────────
    //
    // The underlying data model is `Bt::Aura { unit, key, pred }`; these
    // free functions keep call sites terse and readable. See the design
    // note at the `Bt::Aura` variant definition.

    /// Bot is missing `spell` on itself.
    #[must_use]
    pub fn self_missing(spell: SpellId) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Self_,
            key: AuraKey::Spell(spell),
            pred: AuraPred::Missing,
        }
    }

    /// Bot has `spell` on itself.
    #[must_use]
    pub fn self_has(spell: SpellId) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Self_,
            key: AuraKey::Spell(spell),
            pred: AuraPred::Present,
        }
    }

    /// Current target has `spell`.
    #[must_use]
    pub fn target_has(spell: SpellId) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Target,
            key: AuraKey::Spell(spell),
            pred: AuraPred::Present,
        }
    }

    /// Current target is missing `spell`.
    #[must_use]
    pub fn target_missing(spell: SpellId) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Target,
            key: AuraKey::Spell(spell),
            pred: AuraPred::Missing,
        }
    }

    /// Bot is missing every rank in `ranks` on itself.
    #[must_use]
    pub fn self_missing_any_rank(ranks: &'static [SpellId]) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Self_,
            key: AuraKey::AnyRank(ranks),
            pred: AuraPred::Missing,
        }
    }

    /// Current target has any rank in `ranks`.
    #[must_use]
    pub fn target_has_any_rank(ranks: &'static [SpellId]) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Target,
            key: AuraKey::AnyRank(ranks),
            pred: AuraPred::Present,
        }
    }

    /// Current target is missing every rank in `ranks`.
    #[must_use]
    pub fn target_missing_any_rank(ranks: &'static [SpellId]) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Target,
            key: AuraKey::AnyRank(ranks),
            pred: AuraPred::Missing,
        }
    }

    /// Current target has fewer than `max` stacks of `spell`
    /// (missing counts as 0).
    #[must_use]
    pub fn target_aura_stacks_below(spell: SpellId, max: u8) -> Bt<W> {
        Bt::Aura {
            unit: AuraUnit::Target,
            key: AuraKey::Spell(spell),
            pred: AuraPred::StacksBelow(max),
        }
    }
}
