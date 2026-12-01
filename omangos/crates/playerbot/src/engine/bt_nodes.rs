/// Behavior Tree node types.
///
/// All nodes are allocated once at bot init and reused every tick.
/// Zero heap allocation during the tick loop.
///
/// Design:
/// - Sequence: all children must succeed (left-to-right)
/// - Selector: first child that succeeds wins
/// - `UtilitySelector`: highest-scoring child that succeeds wins (replaces priority queue)
/// - `CooldownGate`: spell cooldown check before running child
/// - Condition: pure predicate on `TickContext`
/// - `ActionLeaf`: issues a command, returns Success/Failure
/// - `PhaseSelector`: routes to a subtree based on current encounter phase
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// Result of a single BT node tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtResult {
    /// Node completed successfully. Parent can continue.
    Success,
    /// Node could not execute or its condition was false. Parent should try next.
    Failure,
    /// Node started a long-running action (e.g. movement) and is still in progress.
    /// Parent should not try other children this tick.
    Running,
}

/// A single node in a behavior tree.
pub trait BtNode<W: World + 'static>: Send {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult;
}

// ── Composite nodes ──────────────────────────────────────────────────────

/// All children must succeed in order. Fails immediately if any child fails.
pub struct Sequence<W: World + 'static> {
    pub children: Vec<Box<dyn BtNode<W>>>,
}

impl<W: World + 'static> BtNode<W> for Sequence<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        for child in &self.children {
            match child.tick(ctx) {
                BtResult::Success => {}
                other => return other,
            }
        }
        BtResult::Success
    }
}

/// First child that returns Success wins. Returns Failure if all children fail.
pub struct Selector<W: World + 'static> {
    pub children: Vec<Box<dyn BtNode<W>>>,
}

impl<W: World + 'static> BtNode<W> for Selector<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        for child in &self.children {
            match child.tick(ctx) {
                BtResult::Failure => {}
                other => return other,
            }
        }
        BtResult::Failure
    }
}

/// Evaluates all children, executes the highest-scoring one that returns Success.
/// Replaces the current C++ priority queue + all-triggers-polled loop.
///
/// Children are (`base_score`, node) pairs. Scores are not multiplied here —
/// individual nodes can adjust by returning Failure to be skipped.
/// The list is iterated in order; if two have equal score, the earlier one wins.
pub struct UtilitySelector<W: World + 'static> {
    /// Sorted descending by score at construction time.
    children: Vec<(f32, Box<dyn BtNode<W>>)>,
}

impl<W: World + 'static> UtilitySelector<W> {
    #[must_use]
    pub fn new(mut children: Vec<(f32, Box<dyn BtNode<W>>)>) -> Self {
        children.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        Self { children }
    }
}

impl<W: World + 'static> BtNode<W> for UtilitySelector<W> {
    /// Run the highest-scoring child that does not fail. Without `bot-debug` nothing is recorded.
    #[cfg(not(feature = "bot-debug"))]
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        for (_, child) in &self.children {
            match child.tick(ctx) {
                BtResult::Failure => {}
                other => return other,
            }
        }
        BtResult::Failure
    }

    /// Run the highest-scoring child that does not fail, recording every child's score into the BT
    /// trace while the bot is traced.
    #[cfg(feature = "bot-debug")]
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        let mut chosen: Option<usize> = None;
        let mut result = BtResult::Failure;
        for (i, (_, child)) in self.children.iter().enumerate() {
            match child.tick(ctx) {
                BtResult::Failure => {}
                other => {
                    chosen = Some(i);
                    result = other;
                    break;
                }
            }
        }
        // Record the decision rationale into the BT trace when tracing is active:
        // every child's score (the losing options included), with the winner
        // flagged. Children carry no name, so the index is their stable label.
        if ctx.monitor_trace.is_some() {
            for (i, (score, _)) in self.children.iter().enumerate() {
                ctx.blackboard
                    .push_utility_score(crate::engine::blackboard::UtilityScore {
                        node: format!("#{i}"),
                        score: *score,
                        chosen: chosen == Some(i),
                    });
            }
        }
        result
    }
}

// ── Decorator nodes ──────────────────────────────────────────────────────

/// Guards a child behind a spell cooldown check.
/// Returns Failure if the spell is still on cooldown (don't try this action).
/// Returns the child's result if the spell is ready.
pub struct CooldownGate<W: World + 'static> {
    pub spell_id: SpellId,
    pub child: Box<dyn BtNode<W>>,
}

impl<W: World + 'static> BtNode<W> for CooldownGate<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        if ctx
            .timers
            .spell_on_cooldown(self.spell_id, ctx.server_time_ms)
        {
            return BtResult::Failure;
        }
        self.child.tick(ctx)
    }
}

/// Guards a child behind a GCD check.
pub struct GcdGate<W: World + 'static> {
    pub child: Box<dyn BtNode<W>>,
}

impl<W: World + 'static> BtNode<W> for GcdGate<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        if ctx.gcd_active() {
            return BtResult::Failure;
        }
        self.child.tick(ctx)
    }
}

/// Inverts Success↔Failure (Running is unchanged).
pub struct Inverter<W: World + 'static> {
    pub child: Box<dyn BtNode<W>>,
}

impl<W: World + 'static> BtNode<W> for Inverter<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        match self.child.tick(ctx) {
            BtResult::Success => BtResult::Failure,
            BtResult::Failure => BtResult::Success,
            BtResult::Running => BtResult::Running,
        }
    }
}

/// Runs child only once per `interval_ms` milliseconds.
/// Returns Failure (not Running) when throttled, so the parent can try alternatives.
pub struct ThrottleGate<W: World + 'static> {
    pub interval_ms: u64,
    pub child: Box<dyn BtNode<W>>,
    last_run_ms: std::cell::Cell<u64>,
}

impl<W: World + 'static> ThrottleGate<W> {
    #[must_use]
    pub fn new(interval_ms: u64, child: Box<dyn BtNode<W>>) -> Self {
        Self {
            interval_ms,
            child,
            last_run_ms: std::cell::Cell::new(0),
        }
    }
}

impl<W: World + 'static> BtNode<W> for ThrottleGate<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        let now = ctx.server_time_ms;
        if now.saturating_sub(self.last_run_ms.get()) < self.interval_ms {
            return BtResult::Failure;
        }
        let result = self.child.tick(ctx);
        if result != BtResult::Failure {
            self.last_run_ms.set(now);
        }
        result
    }
}

// ── Leaf nodes ───────────────────────────────────────────────────────────

/// Pure condition — returns Success if the predicate is true, Failure otherwise.
/// Never issues commands.
#[expect(clippy::type_complexity)]
pub struct Condition<W: World + 'static> {
    pub check: Box<dyn Fn(&TickContext<'_, W>) -> bool + Send>,
}

impl<W: World + 'static> BtNode<W> for Condition<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        if (self.check)(ctx) {
            BtResult::Success
        } else {
            BtResult::Failure
        }
    }
}

/// Command leaf — issues one game command via the interface.
/// Returns Success if the command succeeded, Failure otherwise.
#[expect(clippy::type_complexity)]
pub struct ActionLeaf<W: World + 'static> {
    pub execute: Box<dyn Fn(&mut TickContext<'_, W>) -> BtResult + Send>,
}

impl<W: World + 'static> BtNode<W> for ActionLeaf<W> {
    fn tick(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        (self.execute)(ctx)
    }
}

// ── Convenience constructors ─────────────────────────────────────────────

/// Build a condition node.
pub fn cond<W: World + 'static>(
    check: impl Fn(&TickContext<'_, W>) -> bool + Send + 'static,
) -> Box<dyn BtNode<W>> {
    Box::new(Condition {
        check: Box::new(check),
    })
}

/// Build an action leaf.
pub fn action<W: World + 'static>(
    execute: impl Fn(&mut TickContext<'_, W>) -> BtResult + Send + 'static,
) -> Box<dyn BtNode<W>> {
    Box::new(ActionLeaf {
        execute: Box::new(execute),
    })
}

/// Sequence of boxed nodes.
#[must_use]
pub fn seq<W: World + 'static>(children: Vec<Box<dyn BtNode<W>>>) -> Box<dyn BtNode<W>> {
    Box::new(Sequence { children })
}

/// Selector of boxed nodes.
#[must_use]
pub fn sel<W: World + 'static>(children: Vec<Box<dyn BtNode<W>>>) -> Box<dyn BtNode<W>> {
    Box::new(Selector { children })
}

/// `UtilitySelector` with (score, node) pairs.
#[must_use]
pub fn util<W: World + 'static>(children: Vec<(f32, Box<dyn BtNode<W>>)>) -> Box<dyn BtNode<W>> {
    Box::new(UtilitySelector::new(children))
}

/// `CooldownGate` wrapping a child.
#[must_use]
pub fn cd_gate<W: World + 'static>(
    spell_id: SpellId,
    child: Box<dyn BtNode<W>>,
) -> Box<dyn BtNode<W>> {
    Box::new(CooldownGate { spell_id, child })
}

/// `GcdGate` wrapping a child.
#[must_use]
pub fn gcd_gate<W: World + 'static>(child: Box<dyn BtNode<W>>) -> Box<dyn BtNode<W>> {
    Box::new(GcdGate { child })
}

/// Inverter wrapping a child.
#[must_use]
pub fn not<W: World + 'static>(child: Box<dyn BtNode<W>>) -> Box<dyn BtNode<W>> {
    Box::new(Inverter { child })
}

/// `ThrottleGate` — run at most once per interval.
#[must_use]
pub fn throttle<W: World + 'static>(
    interval_ms: u64,
    child: Box<dyn BtNode<W>>,
) -> Box<dyn BtNode<W>> {
    Box::new(ThrottleGate::new(interval_ms, child))
}

/// Whether the map itself says `caster` may cast `spell_id` at `target` right now, caching the
/// remaining cooldown into the bot's local ledger when it says no.
///
/// A cast action cannot learn this from its own `cast_spell` call. Bot decision runs against a
/// read-only snapshot of the map (`DecideAccess`), where `cast_spell` merely records an intent for
/// the apply phase and answers `true` unconditionally — so reading `spell_cooldown_ms` straight
/// afterwards saw the map as it was *before* the cast, always answered 0, and `set_cooldown`
/// discarded it. Nothing ever armed the ledger, so the wrapping `cd_gate` never gated and the
/// action answered Success on every tick of a multi-minute cooldown, short-circuiting whatever the
/// enclosing selector would otherwise have reached.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady`
pub(crate) fn ready_to_cast<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    spell_id: SpellId,
    target: u64,
) -> bool {
    if ctx.interface.can_cast(spell_id, target) {
        return true;
    }
    let remaining = ctx.interface.spell_cooldown_ms(spell_id);
    ctx.timers
        .set_cooldown(spell_id, remaining, ctx.server_time_ms);
    false
}

/// Cast a spell at a unit target: GCD gate + cooldown gate + cast action.
pub fn cast_on_target<W: World + 'static>(
    spell_id: SpellId,
    target_fn: impl Fn(&TickContext<'_, W>) -> Option<u64> + Send + 'static,
) -> Box<dyn BtNode<W>> {
    gcd_gate(cd_gate(
        spell_id,
        action(move |ctx| {
            if let Some(target) = target_fn(ctx) {
                if !ready_to_cast(ctx, spell_id, target) {
                    return BtResult::Failure;
                }
                if ctx.interface.cast_spell(spell_id, target) {
                    ctx.note_spell_cast(spell_id);
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            } else {
                BtResult::Failure
            }
        }),
    ))
}

/// Cast a spell at the current target.
#[must_use]
pub fn cast_on_current_target<W: World + 'static>(spell_id: SpellId) -> Box<dyn BtNode<W>> {
    cast_on_target(spell_id, |ctx| {
        let h = ctx.self_current_target();
        if h == 0 { None } else { Some(h) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::make_test_ctx;

    #[test]
    fn sequence_succeeds_when_all_children_succeed() {
        let tree = seq(vec![cond(|_| true), cond(|_| true)]);
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
    }

    #[test]
    fn sequence_fails_on_first_failure() {
        let tree = seq(vec![
            cond(|_| true),
            cond(|_| false),
            cond(|_| true), // must not be reached
        ]);
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);
    }

    #[test]
    fn selector_returns_first_success() {
        let tree = sel(vec![
            cond(|_| false),
            cond(|_| true),
            cond(|_| true), // should not be reached
        ]);
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
    }

    #[test]
    fn selector_fails_when_all_children_fail() {
        let tree = sel(vec![cond(|_| false), cond(|_| false)]);
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);
    }

    #[test]
    fn utility_selector_picks_highest_scoring_success() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU8, Ordering};
        let called = Arc::new(AtomicU8::new(0));
        let called2 = called.clone();

        let tree = util(vec![
            (10.0, cond(|_| false)), // highest score but fails
            (
                8.0,
                action(move |_| {
                    called2.fetch_add(1, Ordering::SeqCst);
                    BtResult::Success
                }),
            ),
            (5.0, cond(|_| true)), // lower score, should not be reached
        ]);
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
        assert_eq!(called.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cooldown_gate_blocks_when_spell_on_cd() {
        let tree = cd_gate(SpellId(1234), cond(|_| true));
        let mut owned = make_test_ctx();
        let now = owned.time_ms;
        owned.timers.set_cooldown(SpellId(1234), 5000, now);
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);
    }

    #[test]
    fn cooldown_gate_passes_when_spell_ready() {
        let tree = cd_gate(SpellId(1234), cond(|_| true));
        let mut owned = make_test_ctx();
        assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
    }
}
