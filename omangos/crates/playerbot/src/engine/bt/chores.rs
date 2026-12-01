//! Grind diagnostics counters, the elite-fight gate and the RPG chore destinations.

use super::ChoreKind;
use super::NPC_INTERACT_STOP;
use super::retreat_dest;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

// ── Grind diagnostics ─────────────────────────────────────────────────────
// Process-wide counters, flushed every 60s, to localize "bots wander but never
// fight". Safe (no grid search): all read from `ctx.nearby`, computed on each
// bot's own correct-thread tick. The [GrindStat] line distinguishes:
//   calls≈0           → bots don't even reach grind (mode/dispatch).
//   hadNearby≈0       → bots see nothing nearby (grid/creature loading).
//   hadTarget≈0       → see units but no grindable mob (placement / level).
//   attacked<<hadTgt  → found a target but the attack fails (combat bug).
use std::sync::atomic::{AtomicU64, Ordering};
pub(crate) static GRIND_CALLS: AtomicU64 = AtomicU64::new(0);
pub(crate) static GRIND_HAD_NEARBY: AtomicU64 = AtomicU64::new(0);
pub(crate) static GRIND_HAD_TARGET: AtomicU64 = AtomicU64::new(0);
pub(crate) static GRIND_ATTACKED: AtomicU64 = AtomicU64::new(0);
pub(super) static GRIND_LAST_FLUSH_MS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn maybe_flush_grind_stats(now_ms: u64) {
    let last = GRIND_LAST_FLUSH_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(last) < 60_000 {
        return;
    }
    // First bot past the window claims the flush; the rest skip.
    if GRIND_LAST_FLUSH_MS
        .compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let calls = GRIND_CALLS.swap(0, Ordering::Relaxed);
    let nearby = GRIND_HAD_NEARBY.swap(0, Ordering::Relaxed);
    let target = GRIND_HAD_TARGET.swap(0, Ordering::Relaxed);
    let attacked = GRIND_ATTACKED.swap(0, Ordering::Relaxed);
    let lod = &crate::bot::lod::LOD_COUNTS;
    let full = lod[0].swap(0, Ordering::Relaxed);
    let active = lod[1].swap(0, Ordering::Relaxed);
    let bg = lod[2].swap(0, Ordering::Relaxed);
    let dormant = lod[3].swap(0, Ordering::Relaxed);
    crate::log_debug!(
        "[GrindStat] calls={calls} hadNearby={nearby} hadTarget={target} attacked={attacked} \
         lod[full={full} active={active} bg={bg} dormant={dormant}] (last 60s)"
    );
}

/// Whether the bot is fit to take on elite mobs — the upstream `can fight elite`: it can fight at
/// all (gear above 20% durability and not resurrection-sick — `can fight equal`) AND is in a group.
/// A solo or broken-down bot returns false and grinds only normal mobs.
///
/// The upstream additionally requires every group member to be fit, following, and not needing to
/// vendor; those need per-member durability reads the seam lacks, so this uses the bot's own
/// fitness plus group membership — enough to stop a solo bot from suiciding into elites.
/// upstream: `CanFightEqualValue` / `CanFightEliteValue`.
pub(crate) fn can_fight_elite<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    crate::world::grind::can_fight_elite(&*ctx.interface, ctx.bot_handle, ctx.group_size())
}

// ── Battleground helpers ────────────────────────────────────────────────────

// ── RPG helpers ─────────────────────────────────────────────────────────────

/// How far (yards) a town bot looks for a chore's station: the nearest bearer within the first
/// distance band that holds one. A city's bank, mailbox and flight master often stand 100-150 yards
/// from its square — beyond a fixed errand radius — and a player still walks over to them; upstream
/// RPG reaches them the same way, choosing among the `GenericRpg` travel destinations of the nearest
/// non-empty partition. upstream: `ChooseTravelTargetAction`'s `travelPartitions` (`100, 250, …`).
pub(crate) const CHORE_SEARCH_BANDS: [f32; 2] = [100.0, 250.0];

/// The stand-off destination for a chore's station if it is in reach (see
/// [`CHORE_SEARCH_BANDS`]), else `None`. An NPC chore stops a short distance out from its bearer
/// (never on the model's centre — a `ClickToMove` to the centre walks the bot into it); the mailbox
/// chore stops the same distance out from the mailbox gameobject. Mirrors the "stop in front and
/// face it" pattern of `tick_gather`/`tick_skin`.
pub(crate) fn chore_dest<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    kind: ChoreKind,
) -> Option<(f32, f32, f32)> {
    CHORE_SEARCH_BANDS
        .iter()
        .find_map(|&range| chore_dest_within(ctx, kind, range))
}

/// [`chore_dest`] for one search radius.
fn chore_dest_within<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    kind: ChoreKind,
    range: f32,
) -> Option<(f32, f32, f32)> {
    if kind.is_gameobject() {
        let go = ctx.interface.nearest_mailbox(range)?;
        let p = ctx.interface.gameobject_position(go);
        let bot = ctx.self_pos();
        let dx = bot.x - p.x;
        let dy = bot.y - p.y;
        let len_sq = dx * dx + dy * dy;
        if len_sq < 0.000_1 {
            return Some((p.x, p.y, p.z));
        }
        let inv = NPC_INTERACT_STOP / len_sq.sqrt();
        return Some((p.x + dx * inv, p.y + dy * inv, p.z));
    }
    let npcs = ctx.interface.get_nearby_npcs(range, kind.npc_flag());
    let Some(&npc) = npcs.first() else {
        // A flight master beyond the creature scan (the scan stops at the visibility cells) is
        // still known by its taxi node, the static spot it stands at — walk there; the arrival
        // finds the NPC at the counter.
        if kind == ChoreKind::FlightMaster {
            let me = ctx.self_pos();
            return ctx
                .interface
                .nearest_taxi_node_pos()
                .filter(|node| (node.x - me.x).hypot(node.y - me.y) <= range)
                .map(|node| (node.x, node.y, node.z));
        }
        return None;
    };
    Some(
        retreat_dest(ctx, npc, NPC_INTERACT_STOP).unwrap_or_else(|| {
            let p = ctx.interface.unit_position(npc);
            (p.x, p.y, p.z)
        }),
    )
}

/// Commit the walk to a chore node: hold the stand-off destination + kind on the blackboard.
pub(crate) fn start_walk_to_chore<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    kind: ChoreKind,
    dest: (f32, f32, f32),
) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    ctx.blackboard
        .set(Key::RpgChoreDest, Value::Vec3(dest.0, dest.1, dest.2));
    ctx.blackboard
        .set(Key::RpgChoreKind, Value::U32(kind.as_u32()));
    BtResult::Running
}
