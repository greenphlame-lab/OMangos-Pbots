use crate::bdi::desires::DesireKind;
use crate::bot::state::BotState;
/// AI Level-of-Detail — scales processing depth with human proximity.
///
/// Bots near human players get full BDI/GOAP/BT processing. Bots far
/// from humans get simplified behavior (the host scheduler alone sets how often they tick). This
/// keeps 1,800+ bots affordable while ensuring grouped bots feel alive.
use playerbot_world::World;
use std::sync::atomic::{AtomicU64, Ordering};

/// Diagnostic: how many bots land in each LOD tier (flushed by the `GrindStat`
/// telemetry). Confirms whether "no combat" is because bots are Dormant
/// (no scan) vs Background (should scan but world looks empty).
pub static LOD_COUNTS: [AtomicU64; 4] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// Radius (yards) within which a real human player promotes a solo bot to the `Active` tier — the
/// "human nearby" band in [`AiLod::Active`]'s ~100yd doc. Matched 3D against the map's sessioned
/// players.
const HUMAN_NEARBY_RANGE: f32 = 100.0;

/// AI processing depth tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum AiLod {
    /// Grouped with human, in combat near human, or in instance with human.
    /// Full BDI evaluation (500ms), GOAP on intention change, full BT every tick.
    #[default]
    Full = 0,
    /// Solo but a human player is nearby (~100yd). Life-like behavior,
    /// BDI every 2s, full BT every tick.
    Active = 1,
    /// Solo, no humans nearby, but bot has active goals (grinding, traveling).
    /// BDI every 5s, simplified BT; ticked as often as the host's scheduler picks it.
    Background = 2,
    /// Far from all humans and idle. Near-zero CPU.
    /// No BDI, hold intention, no nearby scan.
    Dormant = 3,
}

impl AiLod {
    /// How often BDI desire evaluation should run at this LOD tier (ms).
    #[must_use]
    pub fn bdi_interval_ms(self) -> u64 {
        match self {
            Self::Full => 500,
            Self::Active => 2_000,
            Self::Background => 5_000,
            Self::Dormant => u64::MAX, // never — hold current intention
        }
    }

    /// Whether reactive subtrees (interrupt, dispel, etc.) should run.
    #[must_use]
    pub fn run_reactive_subtrees(self) -> bool {
        matches!(self, Self::Full | Self::Active)
    }

    /// Whether the nearby-unit scan should run.
    ///
    /// `Background` is included: it's the tier for "solo, no humans nearby, but
    /// the bot has active goals (grinding, traveling)" — so it MUST see the
    /// units around it or it can never find a mob to grind. Without this, bots
    /// far from any human (i.e. all of them when no one is online) had an empty
    /// `nearby` list, so grind found nothing and they only ever wandered. Only
    /// `Dormant` (truly idle, no active desire) skips the scan, for CPU savings.
    /// The scan still runs at the tier's reduced tick rate (~5s for Background).
    #[must_use]
    pub fn should_scan_nearby(self) -> bool {
        matches!(self, Self::Full | Self::Active | Self::Background)
    }
}

/// Determine the LOD tier for a bot based on its current state.
///
/// Called at the start of each tick, before any processing.
pub fn determine_lod<W: World + 'static>(bot: &BotState<W>) -> AiLod {
    let lod = determine_lod_inner(bot);
    if let Some(counter) = LOD_COUNTS.get(lod as usize) {
        counter.fetch_add(1, Ordering::Relaxed);
    }
    lod
}

fn determine_lod_inner<W: World + 'static>(bot: &BotState<W>) -> AiLod {
    use crate::bot::settings::BehaviorMode;
    let has_human_master = bot.master_guid.is_some();
    let in_instance = !bot.is_overworld();

    // Full LOD: grouped with a human or in an instance
    if has_human_master || in_instance {
        return AiLod::Full;
    }

    // A bot that's actually in combat needs fast ticks to fight (and survive)
    // effectively — even solo with no human nearby. Without this a grinding
    // bot would tick once every ~5s mid-fight and lose to a same-level mob.
    if bot.self_in_combat() {
        return AiLod::Full;
    }

    // Active tier: a real human player is physically nearby (~100yd). This is read from the map's
    // sessioned-player set, NOT group membership: the living world fills bot-only parties, and the
    // old `group_size() > 0` heuristic classified every one of those bots as Active — so they never
    // skipped a tick or a nearby scan, and the whole population paid a full tick even with no human
    // online. That was the offline-lag root cause. `human_player_nearby` short-circuits to false
    // when no human is on the map, so the common offline case is a single cheap check.
    if bot.human_player_nearby(HUMAN_NEARBY_RANGE) {
        return AiLod::Active;
    }

    // Background if the bot has an active intention
    if bot.bdi.active_desire() != DesireKind::Idle {
        return AiLod::Background;
    }

    // Deadlock breaker: even with no committed desire, a solo overworld bot
    // must keep scanning so it can SEE a mob and start grinding. Without this it
    // goes Dormant → never scans → never perceives a target → never forms a
    // grind desire → stays Dormant forever, wandering but never fighting (the
    // root cause of "~99% Dormant, 0 in combat"). Only deliberately-idle modes
    // drop to the near-zero-CPU Dormant tier.
    if matches!(
        bot.settings.mode,
        BehaviorMode::Passive | BehaviorMode::Stay
    ) {
        return AiLod::Dormant;
    }
    AiLod::Background
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec};
    use crate::engine::bt::Bt;
    use playerbot_world::{BotRole, MockBot, MockWorld};

    fn solo_overworld_world(group_size: u8, human_nearby: bool) -> MockWorld {
        let mut w = MockWorld::default();
        // Overworld (not an instance), so the instance early-return for Full does not fire.
        w.set_world(MockBot {
            is_overworld: true,
            group_size,
            ..MockBot::default()
        });
        w.set_human_player_nearby(human_nearby);
        w
    }

    fn bot_with(world: MockWorld) -> BotState<MockWorld> {
        BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            BotTrees {
                combat: Bt::Noop,
                world: Bt::Noop,
                dead: Bt::Noop,
                maintenance: Bt::Noop,
            },
        )
    }

    #[test]
    fn bot_only_group_with_no_human_nearby_is_not_active() {
        // The living-world fills bot-only parties (group_size > 0, no human master, no human nearby).
        // The old `group_size() > 0` heuristic mis-promoted every one of them to Active (never skips a
        // tick or scan) — the offline-lag root cause. With proximity-based classification they drop to
        // the throttled Background tier instead.
        let bot = bot_with(solo_overworld_world(3, false));
        let lod = determine_lod_inner(&bot);
        assert_ne!(
            lod,
            AiLod::Active,
            "bot-only group must not read as human-nearby"
        );
        assert_eq!(lod, AiLod::Background);
    }

    #[test]
    fn a_real_human_nearby_promotes_a_solo_bot_to_active() {
        // The faithful signal: an actual human within range lifts even a solo (or bot-grouped) bot to
        // Active so it ticks fully near the player.
        let bot = bot_with(solo_overworld_world(0, true));
        assert_eq!(determine_lod_inner(&bot), AiLod::Active);
    }
}
