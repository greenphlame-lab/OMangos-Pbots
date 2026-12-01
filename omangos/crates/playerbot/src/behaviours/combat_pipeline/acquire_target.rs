//! Targeting + engage. Gated on `ShouldEngage` (which respects Reactivity for ALL roles), an explicit
//! focus command, or the server combat flag (so DPS bots in a group fight acquire targets via
//! `AssistLeader` even when nothing is personally attacking them). Healers entering via
//! `GroupMembersBelow` skip this so they don't auto-attack. Optional: it never stops the pipeline.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `acquire_target` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "acquire_target",
        placements: &[(Tree::CombatPipeline, 500)],
        build: |_| {
            Node::new(Bt::Optional(Box::new(Seq!(
                Sel!(
                    Bt::ShouldEngage,
                    Bt::HasFocusTarget,
                    Bt::InCombat,
                    // PvP: open the targeting pipeline so a nearby enemy player gets acquired even
                    // before the bot is in combat (the targeting subtree picks it via the pvp arm).
                    Seq!(Bt::StrategyEnabled(StrategyFlags::PVP), Bt::EnemyPlayerNear),
                ),
                Sel!(targeting_subtree(), Bt::Noop),
                Bt::EngageTarget,
                Sel!(mark_rti_subtree(), Bt::Noop),
            ))))
        },
    }
}

/// Target selection, in upstream's priority order: a player's explicit order, then the PvP
/// emergency, raid marks, the tank's `tank assist` and DPS focus-fire, and only then the policy's own
/// defend / assist focus, the generic assist / protect / aggressive arms, and attack-back as the
/// last safety net.
///
/// The policy (`bot::policy`) seeds `focus_target` every combat tick — the bot's attacker, a mob on
/// a groupmate, or the leader's target — so a focus arm at the top, as this used to have, won every
/// tick and the marks, the tank's add pickup and DPS focus-fire below it never ran. Only an ORDER
/// (`HasCommandedFocus`: `attack` / `pull` / RTSC) outranks them now; the policy's pick sits beneath
/// as the fallback it is. upstream: the playerbot target values are chosen per role — `tank target`
/// (RTI, then adds hitting the group), `dps target` (RTI, then least-HP attacker), `attack target`
/// (an explicit order) — and the policy's defend/assist mirrors `AttackersValue`'s pool, which those
/// values select from.
#[must_use]
pub(crate) fn targeting_subtree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // An explicit "attack this" order. Always runs first.
        Seq!(Bt::HasCommandedFocus, Bt::FocusAttack),
        // The dungeon coordinator's post-pull order: a crowd-controlled mob it released for the
        // kill (or one a skull overrides) — the only way a bot opens on a CC'd mob (D14).
        Bt::AttackReleasedCc,
        // PvP emergency: a nearby enemy player outranks all PvE target selection (upstream
        // `AttackEnemyPlayersStrategy` fires "attack enemy player" at ACTION_EMERGENCY). Gated on
        // the `pvp` strategy (default-on); transparent (Failure) when no enemy player is near.
        Seq!(
            Bt::StrategyEnabled(StrategyFlags::PVP),
            Bt::AttackEnemyPlayer
        ),
        // Unified RTI priority for every class/role. This leaf handles
        // three phases in order: (a) the bot's assigned RTI icons from
        // `GroupCoordination::tank_focus_targets` walked in canonical
        // kill order — tank-flagged bots also run cooperation/taunt
        // logic so multiple tanks don't steal threat from each other;
        // (b) the bot's `preferred_rti_icon` as a fallback when it has
        // no explicit assignments; (c) the canonical kill order
        // (skull → cross → square → moon → triangle → diamond → circle
        // → star) to engage the first marked mob. Runs BEFORE the
        // generic assist/protect/aggressive arms so raid marks always
        // outrank a leader's arbitrary current selection.
        Bt::AttackRtiPriority,
        // `tank assist`: a tank switches to the group attacker it holds least threat on when that
        // mob is not on it (a loose add on the healer); the rotation's `lose aggro` arm then taunts
        // it. upstream: `TankAssistStrategy` ("tank assist" at relevance 60, above the rotation).
        Seq!(
            Bt::StrategyEnabled(StrategyFlags::TANK_ASSIST),
            Bt::TankAssist
        ),
        // Assist/protect/aggressive target selection.
        Seq!(Sel!(
            // DPS bots focus-fire the lowest-HP attacker (the upstream "dps assist" →
            // "dps target" = RTI → least HP; RTI already ran above). Secures kills instead
            // of the leader-mirroring AssistLeader fallback below.
            Seq!(
                Bt::StrategyEnabled(StrategyFlags::DPS_ASSIST),
                Bt::AttackLeastHp
            ),
            // The policy's own pick (defend self / defend group / assist the leader in a fight)
            // when no mark, pickup or DPS focus-fire chose a target. It stays above the generic
            // assist / protect / aggressive arms: fighting back against what is hitting the bot or
            // its group outranks mirroring a leader's selection.
            Seq!(Bt::HasFocusTarget, Bt::FocusAttack),
            Seq!(Bt::StrategyEnabled(StrategyFlags::ASSIST), Bt::AssistLeader),
            Seq!(
                Bt::StrategyEnabled(StrategyFlags::PROTECT),
                Bt::ProtectAttacker
            ),
            Seq!(
                Bt::ReactivityIs(crate::bot::settings::Reactivity::Aggressive),
                Bt::AttackNearest,
            ),
        ),),
        // Default attack-back fallback — always runs as safety net.
        Seq!(Bt::HasAttackers, Bt::AttackNearest),
    )
}

/// Mark the current target with the bot's preferred raid target icon. Gated on `MARK_RTI` — the
/// Mangosbot addon's "Mark current target" button toggles this flag via `strat ~mark rti`. When
/// `preferred_rti_icon` is `None`, the subtree does nothing (the user can clear it with `rti clear`
/// to stop marking entirely).
fn mark_rti_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::StrategyEnabled(StrategyFlags::MARK_RTI),
        Bt::throttle(3_000, Bt::MarkRtiPreferred),
    )
}
