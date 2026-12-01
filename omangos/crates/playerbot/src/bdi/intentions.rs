/// Intention — the desire a bot is currently pursuing.
///
/// The autonomous intention-selection machinery (urgency scoring,
/// anti-oscillation cooldowns, hysteresis) is gone; behaviour is now
/// decided directly by `bot::policy` and the World-tree fall-through.
/// What remains live is the forced intention set by player commands and
/// RTSC — [`ForcedIntention`] — plus the minimal [`Intention`] that
/// `active_desire()` reads.
use super::desires::DesireKind;
use playerbot_world::UnitHandle;

/// The desire the bot is currently pursuing (when not overridden by a
/// [`ForcedIntention`]).
#[derive(Debug, Clone, Copy)]
pub struct Intention {
    /// Which desire this intention satisfies.
    pub desire: DesireKind,
}

impl Default for Intention {
    fn default() -> Self {
        Self {
            desire: DesireKind::Idle,
        }
    }
}

/// A forced intention from a player command (attack, pull, focus, cc rti,
/// RTSC move/jump).
///
/// When present, this overrides the normal desire evaluation. The bot
/// obeys commands first, thinks for itself second.
///
/// The variants split into two families:
/// - [`ForcedIntention::Desire`] surfaces the commanded desire for the
///   BT and inspection.
/// - [`ForcedIntention::MoveToRtsc`] / [`ForcedIntention::JumpRtsc`] are
///   positional, not goal-shaped. The tick loop's RTSC consumer
///   (`bot::tick::tick_rtsc_forced_intention`) drives `move_to` every
///   tick until arrival, then clears the intention. See Gap #10 / Gap #13
///   in `playerbot-rs/GAPS.md`.
#[derive(Debug, Clone, Copy)]
pub enum ForcedIntention {
    /// Player command satisfied by an autonomous-style desire (kill,
    /// pull, cc, focus). BT executes toward `desire`/`target`.
    Desire {
        desire: DesireKind,
        target: Option<UnitHandle>,
    },
    /// Move to an RTSC waypoint until arrival. `exact` is reserved for
    /// the `PlayerBots` distinction between formation-offset moves and absolute
    /// moves; the consumer treats both the same way today.
    MoveToRtsc { x: f32, y: f32, z: f32, exact: bool },
    /// Two-stage RTSC jump: first walk to `stage1`, then trigger the
    /// jump action toward `stage2`. The consumer flips `at_stage_two`
    /// once stage one is reached so the second tick fires the jump.
    /// `PlayerBots` reference: `RtscAction.cpp:315-344`.
    JumpRtsc {
        stage1: (f32, f32, f32),
        stage2: (f32, f32, f32),
        at_stage_two: bool,
    },
}

impl ForcedIntention {
    /// The autonomous-style desire this intention satisfies, for
    /// monitor/inspection reporting. RTSC variants surface as `Travel`
    /// because that is the closest existing kind.
    #[must_use]
    pub fn desire(&self) -> DesireKind {
        match self {
            Self::Desire { desire, .. } => *desire,
            Self::MoveToRtsc { .. } | Self::JumpRtsc { .. } => DesireKind::Travel,
        }
    }

    /// The unit target, if any. RTSC variants are positional and have
    /// no target.
    #[must_use]
    pub fn target(&self) -> Option<UnitHandle> {
        match self {
            Self::Desire { target, .. } => *target,
            _ => None,
        }
    }

    /// True for the positional RTSC variants — used by the tick loop
    /// to route to the RTSC consumer.
    #[must_use]
    pub fn is_rtsc_positional(&self) -> bool {
        matches!(self, Self::MoveToRtsc { .. } | Self::JumpRtsc { .. })
    }
}
