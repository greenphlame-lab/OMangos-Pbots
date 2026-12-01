//! Hazard / emergency behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! Danger-response leaves + the shared "get to safety" helpers: emergency potion, ground-hazard
//! registration and move-away, the safe-spot / retreat-destination pickers, and the `AoE` cluster
//! counter. `move_to_safe`/`retreat_dest`/`aoe_cluster_count` are shared with the combat rotations.
//! Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Size of the densest cluster of the bot's attackers — `FindMaxDensity`: for each attacker,
/// count the attackers (itself included) within `aoe_radius * 2` of it (2-D), and return the
/// largest such count. `0`/`1` when nothing is packed together, so an `AoE` gate keyed on this only
/// fires on a genuine clump. upstream: `AoeCountValue::FindMaxDensity` / `Calculate`.
pub(crate) fn aoe_cluster_count<W: World + 'static>(ctx: &TickContext<'_, W>) -> u32 {
    let radius = crate::config::get().aoe_radius * 2.0;
    let radius_sq = radius * radius;
    let positions: Vec<(f32, f32)> = ctx
        .attackers
        .iter()
        .map(|&u| {
            let p = ctx.interface.unit_position(u);
            (p.x, p.y)
        })
        .collect();
    let mut max = 0u32;
    for &(ax, ay) in &positions {
        let count = positions
            .iter()
            .filter(|&&(bx, by)| {
                let (dx, dy) = (ax - bx, ay - by);
                dx.mul_add(dx, dy * dy) <= radius_sq
            })
            .count();
        max = max.max(u32::try_from(count).unwrap_or(u32::MAX));
    }
    max
}

/// Drink a health potion when HP is critical, or a mana potion when a mana user
/// is nearly dry. The C++ side finds the right potion in bags and respects the
/// shared potion cooldown (returns false if none usable). Returns Success only
/// when a potion was actually drunk.
pub(crate) fn tick_use_emergency_potion<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    const HP_POTION_PCT: f32 = 0.30;
    const MANA_POTION_PCT: f32 = 0.20;
    if ctx.self_hp_pct() < HP_POTION_PCT && ctx.interface.use_emergency_potion(false) {
        return BtResult::Success;
    }
    let uses_mana = ctx.self_power_type() == 0;
    if uses_mana
        && ctx.self_mana_pct() < MANA_POTION_PCT
        && ctx.interface.use_emergency_potion(true)
    {
        return BtResult::Success;
    }
    BtResult::Failure
}

/// `Bt::RegisterGoHazards`. Cache every gameobject of `entry` the bot can see (e.g. Magmadar's lava
/// bomb GO 177704) into the bot's hazard memory as a `radius`-yard hazard remembered for
/// `duration_ms`, and report whether the bot is standing inside one. upstream:
/// `CloseToGameObjectHazardTrigger::IsActive` — it caches every possible hazard via `AddHazard`
/// regardless of distance, and returns whether the bot is within a hazard's radius.
pub(crate) fn tick_register_go_hazards<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    entry: u32,
    radius: f32,
    duration_ms: u64,
) -> BtResult {
    /// How far to look for hazard GOs. upstream: `nearest game objects no los` =
    /// `sPlayerbotAIConfig.sightDistance` (default 60y).
    const SIGHT: f32 = 60.0;

    let hazards = ctx.interface.gameobject_hazards_by_entry(entry, SIGHT);
    if hazards.is_empty() {
        return BtResult::Failure;
    }
    let expires_at = ctx.server_time_ms.saturating_add(duration_ms);
    let bot = ctx.self_pos();
    let mut inside = false;
    for (guid, pos) in hazards {
        // Cache the hazard either way (so it's remembered after it despawns / the bot leaves range).
        ctx.hazards
            .add_object(guid, pos.x, pos.y, pos.z, radius, expires_at);
        if (bot.x - pos.x).hypot(bot.y - pos.y) <= radius {
            inside = true;
        }
    }
    if inside {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// `Bt::MoveAwayFromHazard`. Step out of the remembered hazard the bot is standing in, to a point
/// clear of EVERY remembered hazard and reachable — trying 10 directions around that hazard, biased
/// perpendicular to the current target so a melee bot keeps the boss in arc. `Running` while
/// relocating; `Failure` when not inside any hazard or no safe exit is found (so it doesn't step from
/// one hazard into another). upstream: `MoveAwayFromHazard::Execute` consuming `HazardsValue`.
pub(crate) fn tick_move_away_from_hazard<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    /// `MoveAwayFromHazard`'s ring of candidate escape directions.
    const ATTEMPTS: u8 = 10;

    let hazards = ctx.hazards.live(ctx.server_time_ms);
    if hazards.is_empty() {
        return ctx.fail_why("no known hazard");
    }
    let bot = ctx.self_pos();
    // The closest hazard the bot is standing inside. upstream: the closest hazard with
    // `distanceToHazard <= hazardRadius`.
    let Some((center, dist)) = hazards
        .iter()
        .map(|hazard| (hazard, (bot.x - hazard.x).hypot(bot.y - hazard.y)))
        .filter(|&(hazard, dist)| dist <= hazard.radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    else {
        return ctx.fail_why(format_args!("not inside any of {} hazards", hazards.len()));
    };
    // Escape to 1.5× the radius from the hazard centre — always outside it. upstream draws
    // `frand(radius, 1.5 × radius)`; the deterministic upper bound avoids RNG on the hot path while
    // guaranteeing the exit.
    let out = center.radius * 1.5;
    // Base direction: perpendicular to the target→hazard line (keeps the bot ~the same distance from
    // the boss), else straight out from the hazard through the bot.
    let base_angle = if let Some(target) = ctx.current_target() {
        let target_pos = ctx.interface.unit_position(target);
        (center.y - target_pos.y).atan2(center.x - target_pos.x) + std::f32::consts::FRAC_PI_2
    } else if dist > 0.001 {
        (bot.y - center.y).atan2(bot.x - center.x)
    } else {
        0.0
    };
    // Try `ATTEMPTS` directions around the hazard; take the first escape point that is clear of EVERY
    // hazard and reachable. upstream: `MoveAwayFromHazard`'s 10-angle search with the `IsHazardNearby`
    // + LoS/`canPathTo` checks (we use `can_reach`, which subsumes ground LoS).
    let increment = std::f32::consts::TAU / f32::from(ATTEMPTS);
    for i in 0..ATTEMPTS {
        let angle = base_angle + increment * f32::from(i);
        let (cx, cy) = (center.x + out * angle.cos(), center.y + out * angle.sin());
        let clear = hazards
            .iter()
            .all(|hazard| (cx - hazard.x).hypot(cy - hazard.y) >= hazard.radius);
        if clear && ctx.interface.can_reach(cx, cy, bot.z) {
            ctx.monitor(format_args!(
                "MOVE: MoveAwayFromHazard dist={dist:.1}y -> ({cx:.0},{cy:.0})",
            ));
            ctx.why(format_args!(
                "inside a hazard ({dist:.1}y of r{:.0}) — stepping out",
                center.radius
            ));
            return if ctx.interface.move_to(cx, cy, bot.z) {
                BtResult::Running
            } else {
                BtResult::Failure
            };
        }
    }
    // Surrounded / no reachable exit — don't step from one hazard into another.
    ctx.fail_why("inside a hazard but no safe reachable exit")
}

pub(crate) fn move_to_safe<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    radius: f32,
) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    // Keep a chosen flee destination for at least this long before re-solving. `get_flee_position`
    // returns the nav point maximising distance to the surrounding pack; when the bot is SURROUNDED
    // that point flips between two roughly-equal options tick to tick. Un-throttled (`flee_subtree` is
    // `Seq(ShouldFlee, FleeFromCombat)`), each tick then issues a dest >2yd from the last, so
    // `start_bot_move`'s 2yd dedup can't hold and the escape spline RESTARTS every tick — the bot
    // jitters ~0.5yd in place and dies without ever running away (observed live: a rogue oscillating
    // among a Razormane pack until it died). Commit to one destination and RUN to it (the dedup then
    // carries a real escape leg); only re-pick after this window or once it's reached. upstream:
    // `FleeManager` holds its destination until reached rather than re-solving every beat.
    const FLEE_COMMIT_MS: u64 = 1_500;
    // Committed flee dest reached (squared yards) → chain a fresh leg further from the pack.
    const REACHED_SQ: f32 = 4.0 * 4.0;

    // Fleeing is an EMERGENCY: abandon any in-progress cast so the cast-movement
    // guard (which blocks moves mid-cast to protect casts) lets the bot actually
    // run. A caster pinned by a pack has its cast pushed back to death by the
    // incoming hits — if it also can't move because "it's casting", it just
    // stands and dies. Survival beats the cast here. Harmless no-op when not
    // casting; cancelling our OWN cast is exactly what a fleeing player does.
    ctx.interface.interrupt_own_cast();

    let now = ctx.server_time_ms;
    let here = ctx.self_pos();
    // Still committed to a flee point that isn't reached and hasn't gone stale? Keep running to the
    // SAME point so the in-flight escape spline is preserved (dedup) instead of restarted.
    if let Some((dx, dy, dz)) = ctx.blackboard.get_vec3(Key::LastSafePosition) {
        let committed_ms = ctx.blackboard.get_u64(Key::LastFleeMs).unwrap_or(0);
        let reached = (dx - here.x).powi(2) + (dy - here.y).powi(2) < REACHED_SQ;
        if !reached && now.saturating_sub(committed_ms) < FLEE_COMMIT_MS {
            if ctx.interface.move_to(dx, dy, dz) {
                return BtResult::Running;
            }
            // The committed point turned unreachable — drop it and re-solve now.
            ctx.blackboard.clear(Key::LastSafePosition);
        }
    }

    // No live commitment (none yet / reached / window elapsed / unreachable) → pick a fresh target.
    // Prefer an enemy-aware flee target (the nav point maximising distance to the surrounding pack)
    // so the bot runs *away* from its attackers; fall back to a plain nav-safe point when no hostile
    // is near or no point scores. upstream: FleeManager::CalculateDestination.
    let dest = ctx
        .interface
        .get_flee_position(radius)
        .or_else(|| ctx.interface.get_safe_position(radius));
    match dest {
        Some(pos) if ctx.interface.move_to(pos.x, pos.y, pos.z) => {
            ctx.blackboard
                .set(Key::LastSafePosition, Value::Vec3(pos.x, pos.y, pos.z));
            ctx.blackboard.set(Key::LastFleeMs, Value::U64(now));
            BtResult::Running
        }
        _ => {
            ctx.blackboard.clear(Key::LastSafePosition);
            BtResult::Failure
        }
    }
}

/// Compute a retreat destination when the bot needs to back away from a target.
///
/// When a master (group leader) exists, the bot retreats **toward the master**
/// at the given `desired_dist` from the target. This keeps ranged bots
/// converging toward the same point instead of scattering in random
/// directions (which would pull additional mobs).
///
/// Falls back to a direct target→bot backpedal when no master is set.
pub(crate) fn retreat_dest<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    target_handle: u64,
    desired_dist: f32,
) -> Option<(f32, f32, f32)> {
    let bot = ctx.self_pos();

    // Prefer retreating toward the master/leader position, but ONLY if
    // that doesn't require running through the target. If the bot is on
    // the opposite side of the target from the master, retreat directly
    // away from the target instead. This prevents ranged bots from
    // running through mobs (and ninja-pulling) to reach the master.
    if let Some(master) = ctx.master_guid {
        let master_pos = ctx.interface.unit_position(master);
        let mx = master_pos.x - ctx.interface.unit_position(target_handle).x;
        let my = master_pos.y - ctx.interface.unit_position(target_handle).y;
        let m_len_sq = mx * mx + my * my;
        if m_len_sq > 0.000_1 {
            // Check if bot and master are on the same side of the target.
            // dot(bot-target, master-target) > 0 means same side.
            let bx = bot.x - ctx.interface.unit_position(target_handle).x;
            let by = bot.y - ctx.interface.unit_position(target_handle).y;
            let dot = bx * mx + by * my;
            if dot > 0.0 {
                // Same side — safe to retreat toward master.
                let inv = desired_dist / m_len_sq.sqrt();
                return Some((
                    ctx.interface.unit_position(target_handle).x + mx * inv,
                    ctx.interface.unit_position(target_handle).y + my * inv,
                    bot.z,
                ));
            }
            // Opposite side — fall through to direct-away retreat below.
        }
    }

    // Fallback: backpedal directly away from target along target→bot line.
    let dx = bot.x - ctx.interface.unit_position(target_handle).x;
    let dy = bot.y - ctx.interface.unit_position(target_handle).y;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 0.000_1 {
        return None;
    }
    let inv = desired_dist / len_sq.sqrt();
    Some((
        ctx.interface.unit_position(target_handle).x + dx * inv,
        ctx.interface.unit_position(target_handle).y + dy * inv,
        bot.z,
    ))
}
