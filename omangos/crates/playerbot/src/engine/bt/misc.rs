//! Miscellaneous behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! The remaining domain leaves that don't group with a larger cluster: protect a threatened ally,
//! attack the lowest-health nearby enemy, and dump bot debug state. Byte-identical: the items move
//! verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

pub(crate) fn tick_protect<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if let Some(protect) = ctx.settings.protect_target {
        let attacker = ctx
            .attackers
            .iter()
            .copied()
            .find(|&a| ctx.interface.unit_current_target(a) == protect);
        if let Some(target) = attacker {
            if ctx.current_target() == Some(target) {
                ctx.pending_target.set(Some(target));
                return BtResult::Success;
            }
            if ctx.attack(target) {
                ctx.monitor(format_args!(
                    "TARGET: Protect -> attack 0x{target:X} (protecting 0x{protect:X})",
                ));
                return BtResult::Success;
            }
        }
    }
    BtResult::Failure
}

// ── World action helpers ────────────────────────────────────────────────────

// `UNIT_NPC_FLAG_*` values are expansion-specific (renumbered in TBC) — see
// `crate::npc_flags`. Using the wrong layout silently scans the wrong NPCs.
/// NPC flag bitmask for vendors.
pub(crate) const NPC_FLAG_VENDOR: u32 = crate::npc_flags::VENDOR;
/// NPC flag bitmask for repair-capable NPCs.
pub(crate) const NPC_FLAG_REPAIR: u32 = crate::npc_flags::REPAIR;
/// NPC flag for quest givers.
pub(crate) const NPC_FLAG_QUESTGIVER: u32 = crate::npc_flags::QUESTGIVER;

/// A bit of life in chat: the bot reacts out loud when it hands in a quest.
/// Fires only on an actual successful turn-in (which is itself throttled and
/// gated on standing at the quest giver), so it's a natural trickle rather
/// than spam. Varied by quest id so consecutive hand-ins don't repeat.
pub(crate) fn say_quest_done<W: World + 'static>(ctx: &mut TickContext<'_, W>, quest_id: u32) {
    const PHRASES: [&str; 6] = [
        "Another one done!",
        "Quest complete!",
        "That's that sorted.",
        "Job's done.",
        "Finally finished that one.",
        "On to the next!",
    ];
    if super::is_self_bot(ctx) || !ctx.interface.bot_human_player_nearby(60.0) {
        return;
    }
    let idx = (quest_id as usize) % PHRASES.len();
    let _ = ctx
        .interface
        .say(PHRASES.get(idx).copied().unwrap_or_default(), 0);
}

/// Stop collecting MORE quests once the bot is carrying a healthy batch — go
/// WORK them instead. Without this, at a hub like Brill (20+ quest givers, all
/// with quests the bot hasn't taken yet) the bot walks from giver to giver
/// forever, never leaving to do the quests it already holds. A real player
/// grabs a handful and heads out. ~8 active quests is a full, workable plate.
pub(crate) const MAX_ACTIVE_QUESTS: usize = 8;

/// `Bt::CrossContinentTravel`. When the blackboard travel destination is on a
/// different continent (map), board a boat/zeppelin toward it. The C++ side
/// returns a state code: 0 no-route, 1 disembarked, 2 riding, 3 boarded,
/// 4 walk-to-dock. Returns `Running` while boarding/riding/walking-to-dock,
/// and `Failure` (so taxi/walk takes over) when the destination is on the
/// current map or no transport route exists.
// Transport state machine: each `state` value is a documented protocol case;
// state 0 (no transport) shares Failure with the unknown `_` arm but stays
// separate for clarity.
/// Focus-fire the lowest-current-HP creature among the bot's attackers — the DPS default after
/// RTI marks (which `AttackRtiPriority` already applied earlier in the targeting subtree), so a
/// group secures kills instead of spreading damage. PvE only: player attackers are skipped, like
/// the upstream `if (attacker->IsPlayer()) return` guard.
///
/// The upstream `FindLeastHpTargetStrategy` also skips group CC marks; the Rust port relies on
/// `AttackRtiPriority`/`AutoCc` running first (a marked CC target is engaged/maintained there) and
/// does not separately model the group-CC-target skip — there is no cheap is-crowd-controlled read
/// on the seam, and the autonomous population's CC use is marginal.
///
/// upstream: `DpsTargetValue` / `LeastHpTargetValue`.
pub(crate) fn tick_attack_least_hp<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// `unit_kind` player tag.
    const KIND_PLAYER: u8 = 1;
    let weakest = ctx
        .attackers
        .iter()
        .copied()
        // `can_attack` keeps a crowd-controlled attacker out: a sheeped mob regenerates and would
        // otherwise read as anything but the weakest only by luck — and hitting it breaks the CC.
        .filter(|&u| {
            ctx.interface.unit_kind(u) != KIND_PLAYER
                && ctx.interface.unit_max_health(u) > 0
                && ctx.interface.can_attack(u)
        })
        .min_by_key(|&u| ctx.interface.unit_health(u));
    match weakest {
        Some(unit) if ctx.current_target() == Some(unit) => {
            ctx.pending_target.set(Some(unit));
            BtResult::Success
        }
        Some(unit) if ctx.attack(unit) => BtResult::Success,
        _ => BtResult::Failure,
    }
}

// ── Implemented action tick handlers ─────────────────────────────────────────

/// Skill id for Fishing (matches `factory::init_trade_skills`).
pub(crate) const SKILL_FISHING: u32 = 356;
