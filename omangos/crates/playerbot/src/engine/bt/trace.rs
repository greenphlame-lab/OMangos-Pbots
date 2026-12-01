//! Ticking a node: [`BtNode::tick`] for `Bt`, and the `bot-debug` decision-trace wrapper (design D32)
//! with the node labels it records.

#[cfg(feature = "bot-debug")]
use super::AuraKey;
use super::Bt;
use crate::engine::bt_nodes::{BtNode, BtResult};
use crate::engine::context::TickContext;
use playerbot_world::World;

// ── BtNode implementation ───────────────────────────────────────────────────

impl<W: World + 'static> BtNode<W> for Bt<W> {
    /// Tick the node. Without `bot-debug` this IS [`Bt::tick_node`] — no branch, no trace. With it,
    /// untraced this is `tick_node` behind one `is_none()` branch; traced (design D32) it records
    /// the node in the tick's decision trace — entered, its result, the reason it stated — and names
    /// it as the requester of any movement it issues, for the movement arbiter's log.
    #[inline]
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        #[cfg(feature = "bot-debug")]
        if ctx.decisions.is_some() {
            return self.tick_traced(ctx);
        }
        self.tick_node(ctx)
    }
}

#[cfg(feature = "bot-debug")]
impl<W: World + 'static> Bt<W> {
    /// Human-readable label for the monitor trace path: `"Name #N"`, where
    /// `Name` is the variant name (or the meaningful `leaf.label` for
    /// [`Bt::Custom`], not the bare `"Custom"`) and `N` is the compiler-assigned
    /// discriminant ordinal — the same number previously surfaced as the opaque
    /// `Discriminant(N)`. Consumed by the inspection `BtTraceView`, the
    /// `omangos-mcp` brain view, and the in-game `.bot` command. `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    pub(super) fn trace_label(&self) -> String {
        // `into()` uses the `strum::IntoStaticStr`-derived `From<&Bt<W>>`, which
        // reads the variant name at compile time with no `W: Debug` bound.
        let name: &str = match self {
            Bt::Custom(leaf) => leaf.label,
            Bt::Named(name, _) => name,
            other => other.into(),
        };
        // `Discriminant<T>` is opaque — no integer accessor, and a data-carrying
        // enum can't be `as`-cast — so recover N from its `Debug` form
        // `Discriminant(37)` by keeping the digits.
        let n: String = format!("{:?}", core::mem::discriminant(self))
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        format!("{name} #{n}")
    }

    /// The traced form of [`BtNode::tick`]: see there.
    #[inline(never)]
    pub(super) fn tick_traced(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        let entered = ctx.decisions.as_mut().and_then(|trace| {
            let entered = trace.enter(|| self.decision_label());
            if matches!(self, Bt::Named(..)) {
                trace.mark_behaviour(entered);
            }
            entered
        });
        let source = self.static_name();
        let prev_source = ctx
            .interface
            .movement_arbiter()
            .map(|arbiter| arbiter.set_source(source));
        let result = self.tick_node(ctx);
        if let Some(prev) = prev_source
            && let Some(arbiter) = ctx.interface.movement_arbiter()
        {
            arbiter.set_source(prev);
        }
        if let Some(trace) = ctx.decisions.as_mut() {
            trace.exit(entered, result);
        }
        result
    }

    /// The node's static name: the variant name, or a [`Bt::Custom`] leaf's own label.
    pub(super) fn static_name(&self) -> &'static str {
        match self {
            Bt::Custom(leaf) => leaf.label,
            Bt::Named(name, _) => name,
            other => other.into(),
        }
    }

    /// The node's label in the decision trace: its [`static_name`](Self::static_name) plus the
    /// parameter that tells two nodes of one variant apart (the spell, the comparison, the child
    /// count, the throttle interval, the movement class).
    pub(super) fn decision_label(&self) -> String {
        let name = self.static_name();
        match self {
            Bt::Seq(children) | Bt::Sel(children) => format!("{name}[{}]", children.len()),
            Bt::Throttle { interval_ms, .. } => format!("{name}({interval_ms}ms)"),
            Bt::MoveClass(class, _) => format!("{name}({class:?})"),
            Bt::Cmp(res, op) => format!("{name}({res:?} {op:?})"),
            Bt::KnowsSpell(spell)
            | Bt::HasRecipe(spell)
            | Bt::TargetCastingSpell(spell)
            | Bt::CastOnSelf(spell)
            | Bt::CastOnTarget(spell)
            | Bt::CastAoEOnTarget(spell)
            | Bt::CancelSelfAura(spell)
            | Bt::HealLowest(spell, _)
            | Bt::HealInjuredParty(spell, _)
            | Bt::DebuffOffTargetAttacker(spell, _)
            | Bt::CcCastOnRti(spell)
            | Bt::CcCastOnNearest(spell)
            | Bt::UseRacial(spell) => format!("{name}({})", spell.raw()),
            Bt::Aura { unit, key, pred } => {
                let key = match key {
                    AuraKey::Spell(spell) => spell.raw().to_string(),
                    AuraKey::AnyRank(ranks) => ranks
                        .first()
                        .map_or_else(|| "any".to_string(), |s| format!("{}+", s.raw())),
                };
                format!("{name}({unit:?} {key} {pred:?})")
            }
            _ => name.to_string(),
        }
    }
}
