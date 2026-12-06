//! Battleground / arena / dungeon-tactics behaviour-tree leaf nodes, extracted from
//! [`super`](super) (the `bt.rs` monolith split).
//!
//! Instanced-group-content leaves: LFG + battleground queue/accept, defend/return-flag/assault
//! objectives, arena engage-setup + peel, dungeon stay-near-tank + avoid-breaking-CC, and the BG
//! capture/attack/flag-carry/node-move/AV-objective leaves. Byte-identical: the items move verbatim
//! from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

pub(crate) fn tick_lfg_accept<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.lfg_accept() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_accept_bg_invite<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.accept_bg_invite() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_bg_capture<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if let Some(pos) = ctx.interface.get_bg_objective() {
        let self_pos = &ctx.self_pos();
        let dist_sq = (self_pos.x - pos.x).powi(2) + (self_pos.y - pos.y).powi(2);
        if dist_sq > 25.0 {
            if ctx.interface.move_to(pos.x, pos.y, pos.z) {
                return BtResult::Running;
            }
        } else if ctx.interface.capture_bg_objective() {
            return BtResult::Success;
        }
    }
    BtResult::Failure
}

pub(crate) fn tick_bg_attack<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let enemies = ctx.interface.get_nearby_enemies(30.0);
    if let Some(&enemy) = enemies.first()
        && ctx.attack(enemy)
    {
        return BtResult::Success;
    }
    BtResult::Failure
}

/// Run a held Warsong Gulch enemy flag home to the bot's own base flag stand. The capture itself is
/// fired by the bot's maintenance `ActivateAreaTrigger` upkeep once it stands on the base capture
/// area-trigger (the same path a real player's client-reported crossing uses), so this leaf only has
/// to get the carrier there and hold. `Failure` when the bot is not a carrier — transparent, the
/// rest of the BG tree runs.
///
/// upstream: classic/.../strategy/actions/BattleGroundTactics.cpp — the flag-carrier branch that
/// moves the carrier to `WS_FLAG_POS_*` (its own base) via `FlagCarrierValue`.
pub(crate) fn tick_carry_flag_to_base<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    /// "Parked at the stand" radius², squared yards — close enough for the capture area-trigger
    /// volume to contain the bot.
    const AT_BASE_SQ: f32 = 6.0 * 6.0;

    let Some(home) = ctx.interface.bot_wsg_carry_home() else {
        return BtResult::Failure;
    };
    let pos = ctx.self_pos();
    if (pos.x - home.x).powi(2) + (pos.y - home.y).powi(2) <= AT_BASE_SQ {
        // At our flag stand — hold while the capture area-trigger resolves the score (it needs our
        // own flag home, which it re-checks). Claiming the tick stops the bot wandering off.
        return BtResult::Success;
    }
    ctx.monitor(format_args!(
        "BG: carry flag home -> ({:.0},{:.0})",
        home.x, home.y
    ));
    if ctx.interface.move_to(home.x, home.y, home.z) {
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// The bot's `bg role` value (`urand(0,9)`), lazily rolled and remembered on the blackboard. It
/// splits defenders (`<5`) from attackers and supporters (`<4`) across a team. upstream: the `bg role`
/// value, set to `urand(0,9)` when the bot joins / re-picks.
fn bg_role<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> u8 {
    use crate::engine::blackboard::{Key, Value};
    if let Some(role) = ctx.blackboard.get_u32(Key::BgRole) {
        return u8::try_from(role).unwrap_or(0);
    }
    let role = u8::try_from(ctx.interface.random_u32(0, 9)).unwrap_or(0);
    ctx.blackboard.set(Key::BgRole, Value::U32(u32::from(role)));
    role
}

/// `Bt::BgMoveToNode`. In a node battleground (Arathi Basin / Alterac Valley), walk to the node the
/// bot's team+role should contest or defend — picking one and *committing* to it for ~40-60s (a
/// decaying keep-probability) rather than re-deciding every tick or drifting to the nearest banner.
/// `Running` while travelling; `Failure` once within capture range (so `BgCaptureObjective` assaults
/// the banner) or in a non-node BG. upstream: `BGTactics::selectObjective` (AB/AV) + the
/// `botSelectedObjectives` / `botObjectiveSelectionTime` sticky-objective machinery.
pub(crate) fn tick_bg_move_to_node<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    /// Within this radius (squared) the node banner is in range — hand off to `BgCaptureObjective`.
    const AT_NODE_SQ: f32 = 10.0 * 10.0;
    /// "Close to the objective" radius — within it the bot commits longer. upstream: `< 50.0f`.
    const NEAR_DIST: f32 = 50.0;
    /// Base commit before the keep-probability starts decaying. upstream: 60s near / 40s far.
    const COMMIT_NEAR_MS: u64 = 60_000;
    const COMMIT_FAR_MS: u64 = 40_000;

    let role = bg_role(ctx);
    let valid = ctx.interface.bot_bg_valid_nodes(role);
    if valid.is_empty() {
        ctx.blackboard.clear(Key::BgObjectiveNode);
        return BtResult::Failure;
    }
    let pos = ctx.self_pos();

    // Keep the committed objective if it's still valid and the (decaying) keep-probability roll
    // passes; otherwise pick a fresh one and commit to it. upstream: the probability-to-keep gate.
    let committed = ctx.blackboard.get_u32(Key::BgObjectiveNode).unwrap_or(0);
    let kept = if committed != 0 {
        valid
            .iter()
            .copied()
            .find(|(index, _)| index + 1 == committed)
            .filter(|(_, node)| {
                let chosen_at = ctx
                    .blackboard
                    .get_u64(Key::BgObjectiveTimeMs)
                    .unwrap_or(ctx.server_time_ms);
                let elapsed = ctx.server_time_ms.saturating_sub(chosen_at);
                let commit = if (pos.x - node.x).hypot(pos.y - node.y) < NEAR_DIST {
                    COMMIT_NEAR_MS
                } else {
                    COMMIT_FAR_MS
                };
                // 100% until the commit window, then -1%/sec. upstream:
                // `probabilityToKeepSameObjective -= 0.01 * secondsPast`.
                let keep_pct = 100u32.saturating_sub(
                    u32::try_from(elapsed.saturating_sub(commit) / 1000).unwrap_or(u32::MAX),
                );
                ctx.interface.random_u32(0, 100) <= keep_pct
            })
    } else {
        None
    };

    let (_index, node) = if let Some(kept) = kept {
        kept
    } else {
        // Commit to a fresh valid node, chosen at random (spreads bots across the objectives). A bot
        // that just gave up on its node picks a DIFFERENT one when there is any other, so a re-roll
        // actually moves it on. upstream: `uniqueObjectives.erase(lastObj)` before the re-pick.
        let fresh: Vec<(u32, playerbot_world::BotPosition)> = valid
            .iter()
            .copied()
            .filter(|(index, _)| index + 1 != committed)
            .collect();
        let pool = if fresh.is_empty() { &valid } else { &fresh };
        let pick = usize::try_from(
            ctx.interface
                .random_u32(0, u32::try_from(pool.len().saturating_sub(1)).unwrap_or(0)),
        )
        .unwrap_or(0);
        let Some(&chosen) = pool.get(pick) else {
            return BtResult::Failure;
        };
        ctx.blackboard
            .set(Key::BgObjectiveNode, Value::U32(chosen.0 + 1));
        ctx.blackboard
            .set(Key::BgObjectiveTimeMs, Value::U64(ctx.server_time_ms));
        chosen
    };

    if (pos.x - node.x).powi(2) + (pos.y - node.y).powi(2) <= AT_NODE_SQ {
        return BtResult::Failure;
    }
    if ctx.interface.move_to(node.x, node.y, node.z) {
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// `Bt::BgEscortFlagCarrier`. In Warsong Gulch, move to the flag carrier the bot should escort (our
/// own) or hunt (the enemy's), chosen by the `bot_wsg_flag_carrier_target` seam. `Running` while
/// closing, `Success` once on station (near the carrier), `Failure` when there's no carrier to
/// escort/hunt — so the bot falls through to grabbing the flag, and it's transparent outside WSG.
/// upstream: the WSG flag-carrier branches of `BGTactics::selectObjective`.
pub(crate) fn tick_bg_escort_flag_carrier<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    /// On-station radius (squared) — close enough to guard / engage; combat then takes over.
    const ON_STATION_SQ: f32 = 8.0 * 8.0;

    // Supporters (`bg role < 4`) escort our carrier; the rest hunt the enemy carrier.
    let supporter = bg_role(ctx) < 4;
    let Some(target) = ctx.interface.bot_wsg_flag_carrier_target(supporter) else {
        return BtResult::Failure;
    };
    let pos = ctx.self_pos();
    if (pos.x - target.x).powi(2) + (pos.y - target.y).powi(2) <= ON_STATION_SQ {
        return BtResult::Success;
    }
    if ctx.interface.move_to(target.x, target.y, target.z) {
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// `Bt::BgMoveToAvObjective`. In Alterac Valley, move to the bot's highest-priority endgame
/// objective (chosen by the `bot_av_endgame_target` seam from the AV match state + the bot's bg
/// role): rush the enemy general once its towers are down, rally on / attack the enemy captain
/// (non-supporters), or contest a nearby Snowfall graveyard (supporters). `Running` while closing,
/// `Success` once on station (the combat FSM then engages the boss/captain, since the whole BG
/// subtree is gated `InCombat.not()`), `Failure` when there's no endgame objective — so the bot
/// falls through to the node rotation, and it's transparent outside AV. upstream:
/// `BGTactics::SelectAvObjective{Alliance,Horde}`.
pub(crate) fn tick_bg_move_to_av_objective<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    /// On-station radius (squared) — close enough that combat takes over.
    const ON_STATION_SQ: f32 = 8.0 * 8.0;

    let role = bg_role(ctx);
    let Some(target) = ctx.interface.bot_av_endgame_target(role) else {
        return BtResult::Failure;
    };
    let pos = ctx.self_pos();
    if (pos.x - target.x).powi(2) + (pos.y - target.y).powi(2) <= ON_STATION_SQ {
        return BtResult::Success;
    }
    if ctx.interface.move_to(target.x, target.y, target.z) {
        BtResult::Running
    } else {
        BtResult::Failure
    }
}
