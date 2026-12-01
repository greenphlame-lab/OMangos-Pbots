/// BDI (Belief-Desire-Intention) layer — the bot's "psychology."
///
/// Manages what the bot believes about the world and what it is committed
/// to doing. The autonomous desire-scoring / GOAP-planning pass this layer
/// once drove is gone — behaviour is now decided directly by `bot::policy`
/// and the World-tree fall-through. What remains is live:
///
/// - `beliefs` — the perception snapshot read by combat/heal BT nodes and
///   inspection (refreshed every tick from `beliefs::update`).
/// - `personality` — per-bot weights tunable via the `personality` command.
/// - `intention` / `forced_intention` — the current/forced desire, driven
///   by player commands and RTSC (see `bot::tick::tick_rtsc_forced_intention`).
pub mod beliefs;
pub mod desires;
pub mod intentions;
pub mod personality;

use beliefs::BeliefSet;
use desires::DesireKind;
use intentions::{ForcedIntention, Intention};
use personality::Personality;

use crate::bot::state::PlayerClass;
use crate::engine::blackboard::{Blackboard, Key as BbKey, Value as BbValue};
use playerbot_world::BotRole;

/// BDI state for one bot. Lives as a field on `BotState`.
pub struct BdiState {
    /// Current beliefs about the world. Updated every tick.
    pub beliefs: BeliefSet,
    /// Previous tick's beliefs (for diff detection).
    pub prev_beliefs: BeliefSet,
    /// Per-bot personality weights (tunable via the `personality` command).
    pub personality: Personality,
    /// Current committed intention (holds the current/forced desire).
    pub intention: Intention,
    /// Forced intention from a player command / RTSC (overrides autonomous
    /// behaviour). See `bot::tick::tick_rtsc_forced_intention`.
    pub forced_intention: Option<ForcedIntention>,
    /// Whether the intention changed this tick (set by command/RTSC handlers).
    pub intention_changed: bool,
}

impl BdiState {
    /// Create a new BDI state with role-appropriate personality defaults.
    #[must_use]
    pub fn new(_class: PlayerClass, role: BotRole) -> Self {
        Self {
            beliefs: BeliefSet::default(),
            prev_beliefs: BeliefSet::default(),
            personality: Personality::default_for_role(role),
            intention: Intention::default(),
            forced_intention: None,
            intention_changed: false,
        }
    }

    /// The current active desire (forced or autonomous).
    #[must_use]
    pub fn active_desire(&self) -> DesireKind {
        if let Some(forced) = &self.forced_intention {
            forced.desire()
        } else {
            self.intention.desire
        }
    }
}

/// Write the current BDI intention to the blackboard so BT nodes and
/// inspection can read it.
pub fn write_to_blackboard(state: &BdiState, bb: &mut Blackboard) {
    bb.set(
        BbKey::BdiActiveDesire,
        BbValue::U32(state.active_desire() as u32),
    );
    bb.set(
        BbKey::BdiIntentionChangedThisTick,
        BbValue::Bool(state.intention_changed),
    );
}
