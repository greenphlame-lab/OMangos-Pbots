//! PvP behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith split).
//!
//! World-PvP engagement: detect a nearby alive enemy player, select one, and attack it (plus the WSG
//! flag-carrier focus auras + aggro-range consts). Byte-identical: the items move verbatim from
//! `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, UnitHandle, World};

/// WSG flag auras carried by an enemy flag-runner. upstream `EnemyPlayerValue` focuses the carrier:
/// a Horde bot wants the player holding `23333`, an Alliance bot the player holding `23335`. Only
/// ever held inside a battleground.
const WSG_FLAG_AURA_HORDE_FOCUS: SpellId = SpellId(23333);
const WSG_FLAG_AURA_ALLIANCE_FOCUS: SpellId = SpellId(23335);

/// PvP aggro range — how close an enemy player must be before the bot proactively engages it.
const PVP_AGGRO_RANGE: f32 = 40.0;

/// Whether a unit is an alive enemy player (`unit_kind == 1`). The hostile scan already excludes
/// friendlies, so any player it returns is an enemy.
fn is_alive_enemy_player<W: World + 'static>(ctx: &TickContext<'_, W>, u: UnitHandle) -> bool {
    ctx.interface.unit_kind(u) == 1 && ctx.interface.unit_is_alive(u)
}

/// Any alive hostile player within PvP range — the `enemy player near` gate. A live-duel opponent
/// also counts (it stays same-faction, so it is fetched separately, not via the hostile scan).
pub(crate) fn has_nearby_enemy_player<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    ctx.interface.bot_duel_opponent() != 0
        || ctx
            .interface
            .get_nearby_units(PVP_AGGRO_RANGE, true)
            .iter()
            .any(|&u| is_alive_enemy_player(ctx, u))
}

/// Pick the best enemy player to attack. upstream `EnemyPlayerValue::Calculate`: a live-duel
/// opponent first, then a BG flag carrier, then nearest (melee) / lowest current HP (ranged).
fn select_enemy_player<W: World + 'static>(ctx: &TickContext<'_, W>) -> Option<UnitHandle> {
    // 1) Duel opponent (same-faction, so it never appears in the hostile scan).
    let opp = ctx.interface.bot_duel_opponent();
    if opp != 0 {
        return Some(opp);
    }

    let players: Vec<UnitHandle> = ctx
        .interface
        .get_nearby_units(PVP_AGGRO_RANGE, true)
        .iter()
        .copied()
        .filter(|&u| is_alive_enemy_player(ctx, u))
        .collect();
    if players.is_empty() {
        return None;
    }

    // 2) An enemy flag carrier is the priority kill (`unit_team == 1` is Horde).
    let focus_aura = if ctx.interface.unit_team(ctx.bot_handle) == 1 {
        WSG_FLAG_AURA_HORDE_FOCUS
    } else {
        WSG_FLAG_AURA_ALLIANCE_FOCUS
    };
    if let Some(&carrier) = players
        .iter()
        .find(|&&p| ctx.interface.has_aura(p, focus_aura))
    {
        return Some(carrier);
    }

    // 3) Melee close on the nearest; ranged finish the lowest-HP.
    if ctx.is_ranged_or_healer() {
        players
            .into_iter()
            .min_by_key(|&p| ctx.interface.unit_health(p))
    } else {
        players.into_iter().min_by(|&a, &b| {
            ctx.interface
                .unit_distance(a)
                .total_cmp(&ctx.interface.unit_distance(b))
        })
    }
}

/// Engage the best enemy player (the `pvp` strategy's emergency action). Re-targets even mid-fight,
/// so a nearby enemy player preempts a PvE target. Transparent (Failure) when none is near.
pub(crate) fn tick_attack_enemy_player<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    match select_enemy_player(ctx) {
        Some(p) if ctx.current_target() == Some(p) => {
            ctx.pending_target.set(Some(p));
            BtResult::Success
        }
        Some(p) if ctx.attack(p) => {
            ctx.monitor(format_args!("PVP: attack enemy player 0x{p:X}"));
            BtResult::Success
        }
        _ => BtResult::Failure,
    }
}
