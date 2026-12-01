//! Threat / tank / assist behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! Threat-management leaves: aggro pull detection, high-threat handling + threat dump (Fade / Feign
//! Death / Vanish / Soulshatter), focus-fire the leader's target, and the tank's `tank assist` /
//! `lose aggro` leaves. Byte-identical: the items move verbatim from `bt.rs`.

use crate::bot::settings::StrategyFlags;
use crate::bot::state::PlayerClass;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{UnitHandle, World};

use super::{FADE, FEIGN_DEATH, SOULSHATTER, VANISH, is_self_bot, qtrace};

pub(crate) fn tick_pulling_aggro<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    if let Some(target) = ctx.current_target() {
        let my_threat = ctx.interface.get_unit_threat(target, ctx.bot_handle);
        let threat_list = ctx.interface.get_threat_list(target);
        if let Some(top) = threat_list.first() {
            return my_threat > top.threat * 0.9 && top.unit != ctx.bot_handle;
        }
    }
    false
}

/// `threat` strategy high-threat band: the relative threat (%) at or above
/// which a grouped bot holds its rotation. upstream `HighThreatTrigger`: 80.
const HIGH_THREAT_PCT: f32 = 80.0;

/// Projection horizon for the high-threat delta check, in ms. upstream
/// `HighThreatTrigger`: `GetDelta(5.0f)` over a 5-second window and a 5-second
/// look-ahead (`deltaThreat * 5.0f`).
const THREAT_PROJECTION_MS: u64 = 5_000;

/// `threat` strategy AoE-suppression band: the max relative threat (%) across all attackers at or
/// above which a grouped bot stops casting AoE-typed abilities (they would spread threat over the
/// whole pack). upstream `ThreatMultiplier::GetValue`: `threat "aoe" >= 50` → relevance 0 for
/// `ACTION_THREAT_AOE` actions.
const AOE_THREAT_SUPPRESS_PCT: f32 = 50.0;

/// The bot's threat as a percentage of the tank's threat on its target, with
/// upstream `ThreatValue::Calculate`'s edge cases. `tank < 0` encodes "no group
/// tank found" (upstream's `maxThreat` starts at `-1`). Returns `0.0` for every
/// "no throttle" case so the `>= HIGH_THREAT_PCT` test below fails cleanly.
///
/// Computed in `f32` rather than truncated to `u8` like upstream: the C++ cast
/// would wrap any value above 255% back into the low byte (a latent bug that
/// could *disable* the throttle at extreme over-threat); comparing in `f32`
/// preserves the intended "≥80% → hold" semantics.
pub(crate) fn relative_threat_pct(
    my: f32,
    tank: f32,
    target_in_combat: bool,
    fleeing: bool,
) -> f32 {
    // No group tank known → no relative threat to manage.
    if tank < 0.0 {
        return 0.0;
    }
    // Tank holds zero threat while the mob fights and isn't running → the tank
    // has lost (or never had) aggro: treat as maximum threat.
    if target_in_combat && tank == 0.0 && !fleeing {
        return 100.0;
    }
    // A fleeing mob the tank still out-threats isn't worth throttling for.
    if tank > 0.0 && fleeing {
        return 0.0;
    }
    if tank <= 0.0 {
        return 0.0;
    }
    my * 100.0 / tank
}

/// upstream `HighThreatTrigger::IsActive` decision. `projected` is `Some(t)`
/// only when the bot's threat is *rising* (positive delta) and was not just
/// re-sampled this tick — i.e. when the 5-second look-ahead applies; `t` is the
/// projected threat. The bot holds unless that projection shows it staying
/// below the tank.
pub(crate) fn high_threat_holds(pct: f32, projected: Option<f32>, tank: f32) -> bool {
    if pct < HIGH_THREAT_PCT {
        return false;
    }
    if let Some(projected) = projected
        && projected < tank
    {
        return false; // won't overtake the tank within the look-ahead — keep going
    }
    true
}

/// The max threat any living group tank (other than this bot) holds on `target`. `-1.0` encodes "no
/// group / no tank found", matching upstream `TankThreatValue`'s `maxThreat` sentinel so the
/// percentage formula in [`relative_threat_pct`] reads it as "no throttle".
fn max_tank_threat_on<W: World + 'static>(ctx: &TickContext<'_, W>, target: UnitHandle) -> f32 {
    let Some(gs) = ctx.group_state else {
        return -1.0;
    };
    let mut tank = -1.0_f32;
    for t in gs
        .coordination
        .main_tank()
        .into_iter()
        .chain(gs.coordination.off_tanks())
    {
        if t != ctx.bot_handle && ctx.interface.unit_is_alive(t) {
            tank = tank.max(ctx.interface.get_unit_threat(target, t));
        }
    }
    tank
}

/// The bot's max relative threat (%) across all alive attackers — upstream `ThreatValue` with the
/// `"aoe"` qualifier: for each "possible attack target", the bot's own threat as a percentage of the
/// tank's threat on that mob, taking the worst (highest) case. `0.0` when ungrouped.
pub(crate) fn aoe_threat_pct<W: World + 'static>(ctx: &TickContext<'_, W>) -> f32 {
    if ctx.group_state.is_none() {
        return 0.0;
    }
    let mut max_pct = 0.0_f32;
    for &attacker in ctx.attackers {
        if !ctx.interface.unit_is_alive(attacker) {
            continue;
        }
        let my = ctx.interface.get_unit_threat(attacker, ctx.bot_handle);
        let tank = max_tank_threat_on(ctx, attacker);
        let in_combat = ctx.interface.unit_in_combat(attacker);
        let fleeing = ctx.interface.unit_is_fleeing(attacker);
        max_pct = max_pct.max(relative_threat_pct(my, tank, in_combat, fleeing));
    }
    max_pct
}

/// Whether AoE-typed casts should be suppressed this tick. upstream `ThreatMultiplier`: the `threat`
/// multiplier is only installed by the opt-in `threat` strategy, applies only in a group, and zeroes
/// `ACTION_THREAT_AOE` actions once the bot's area-of-effect threat reaches 50% — so it stops
/// spreading threat across the pull before it rips the whole pack off the tank.
pub(crate) fn aoe_threat_suppressed<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    let threat_strategy = ctx.settings.strategies.has_any(StrategyFlags::THREAT);
    threat_strategy && aoe_threat_pct(ctx) >= AOE_THREAT_SUPPRESS_PCT
}

pub(crate) fn tick_high_threat<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    // upstream ThreatMultiplier: threat management only matters in a group.
    if ctx.group_state.is_none() {
        return false;
    }
    let Some(target) = ctx.current_target() else {
        return false;
    };

    let my = ctx.interface.get_unit_threat(target, ctx.bot_handle);
    let tank = max_tank_threat_on(ctx, target);

    let in_combat = ctx.interface.unit_in_combat(target);
    let fleeing = ctx.interface.unit_is_fleeing(target);
    let pct = relative_threat_pct(my, tank, in_combat, fleeing);

    // Log this tick's threat sample. A freshly logged value means upstream's
    // `lastTime == now`, which skips the delta projection (the bot just holds).
    let logged = ctx.threat_log.sample(target, my, ctx.server_time_ms);
    let projected = if logged {
        None
    } else {
        let delta = ctx
            .threat_log
            .delta_per_ms(my, ctx.server_time_ms, THREAT_PROJECTION_MS);
        // upstream only projects while threat is rising (`deltaThreat > 0`).
        (delta > 0.0).then(|| my + delta * crate::num::f32_from_u64(THREAT_PROJECTION_MS))
    };

    high_threat_holds(pct, projected, tank)
}

pub(crate) fn tick_threat_dump<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let spell = match ctx.class {
        PlayerClass::Priest => FADE,
        PlayerClass::Hunter => FEIGN_DEATH,
        PlayerClass::Rogue => VANISH,
        PlayerClass::Warlock => SOULSHATTER,
        _ => return BtResult::Failure,
    };
    let me = ctx.bot_handle;
    if ctx.interface.can_cast(spell, me) && ctx.interface.cast_spell(spell, me) {
        ctx.note_spell_cast(spell);
        let name = ctx.spell_name(spell);
        ctx.monitor(format_args!("REACTIVE: ThreatDump {name}"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_focus_attack<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if let Some(focus) = ctx.settings.focus_target {
        // Validate the focus target is actually attackable — a stale or
        // incorrectly-set focus (e.g. friendly player from "focus heal")
        // should not block the targeting pipeline every tick. Use `can_attack`
        // (not `is_attackable`) so NEUTRAL quest mobs the bot deliberately
        // engages aren't rejected as "not attackable".
        if !ctx.interface.can_attack(focus) {
            ctx.monitor(format_args!(
                "TARGET: FocusAttack -> 0x{focus:X} not attackable, clearing",
            ));
            // Can't mutate settings from ctx, but the FSM exit handler
            // will clean up focus_target when combat drops. Return
            // Failure so targeting falls through to other subtrees.
            return BtResult::Failure;
        }
        if is_self_bot(ctx) {
            // Distance to the FOCUS itself (the old trace measured current_target,
            // which is None for a caster, so it always printed -1). focusDist
            // tells us far (>30 = needs to close / pathing problem) vs near
            // (<30 but not casting = line-of-sight / facing).
            let focus_dist = ctx.interface.unit_distance(focus);
            let los = ctx.interface.has_los(focus);
            let can = ctx
                .interface
                .can_cast(crate::data::spells::vanilla::mage::FIREBALL, focus);
            qtrace(
                ctx,
                &format!(
                    "FocusAttack focus=0x{focus:X} focusDist={focus_dist:.0} los={los} canCastFB={can} casting={}",
                    ctx.self_is_casting()
                ),
            );
        }
        // Caster/ranged: just make the focus the rotation's target. The actual
        // attack decision (hold at range and cast / auto-shoot / OOM-melee) is
        // owned by EngageTarget, which runs right after targeting — so don't
        // touch auto-attack here (doing both would start/stop it every tick).
        if ctx.is_ranged_or_healer() {
            ctx.pending_target.set(Some(focus));
            return BtResult::Success;
        }
        if ctx.current_target() == Some(focus) {
            ctx.pending_target.set(Some(focus));
            return BtResult::Success;
        }
        if ctx.attack(focus) {
            ctx.monitor(format_args!("TARGET: FocusAttack -> 0x{focus:X}"));
            return BtResult::Success;
        }
        ctx.monitor(format_args!(
            "TARGET: FocusAttack -> attack(0x{focus:X}) REFUSED",
        ));
    }
    BtResult::Failure
}

/// `Bt::HasTankFocusTarget`. Returns true if the bot has at least one
/// `tank_focus_target` icon assigned that resolves to a live attackable
/// unit on the server. This is the "should I enter combat" gate that
/// lets tanks auto-engage marked mobs after `@all tank <icon>` — without
/// it, a defensive-reactivity tank would stand still until hit, even
/// with a skull painted on a mob right next to them.
pub(crate) fn tick_has_tank_focus_target<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    let Some(gs) = ctx.group_state else {
        return false;
    };
    let mut icons = [0u8; 8];
    let count = gs
        .coordination
        .tank_target_icons(ctx.bot_handle, &mut icons);
    for icon in icons.iter().take(count).copied() {
        if let Some(unit) = ctx.interface.get_unit_with_raid_icon(icon)
            && ctx.interface.is_attackable(unit)
        {
            return true;
        }
    }
    false
}

/// The group's attackers, as upstream's `AttackersValue` gathers them for a grouped bot: the units
/// attacking the bot itself, and every nearby unit whose victim is a live group member within sight
/// of it. upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/AttackersValue.cpp
/// `AttackersValue::Calculate` (`AddTargetsOf(bot)` + `AddTargetsOf(group)`, members within range).
pub(crate) fn group_attackers<W: World + 'static>(ctx: &TickContext<'_, W>) -> Vec<UnitHandle> {
    let mut out: Vec<UnitHandle> = ctx.attackers.to_vec();
    if ctx.group_state.is_none() && ctx.master_guid.is_none() {
        return out;
    }
    let members = ctx.group_members();
    let sight = crate::config::get().sight_distance;
    for &unit in ctx.nearby {
        if unit == 0 || unit == ctx.bot_handle || out.contains(&unit) {
            continue;
        }
        let victim = ctx.interface.unit_current_target(unit);
        if victim != 0
            && victim != ctx.bot_handle
            && members.contains(&victim)
            && ctx.interface.unit_is_alive(victim)
            && ctx.interface.unit_distance(victim) <= sight
        {
            out.push(unit);
        }
    }
    out
}

/// The mob a tank should hold next: of the group's attackers that it may fight (alive, attackable,
/// not crowd-controlled, not one the coordinator holds for crowd control), the one it has the least
/// threat on — the first such when several tie. upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/values/TankTargetValue.cpp
/// `FindTargetForTankStrategy::CheckAttacker` (`IsCcTarget` skip, `minThreat - threat > 0.1`)
/// behind `TankTargetValue::Calculate` (whose raid-mark arm is `Bt::AttackRtiPriority`, above).
pub(crate) fn tank_target<W: World + 'static>(ctx: &TickContext<'_, W>) -> Option<UnitHandle> {
    let mut best: Option<(UnitHandle, f32)> = None;
    for unit in group_attackers(ctx) {
        if !ctx.interface.unit_is_alive(unit)
            || !ctx.interface.can_attack(unit)
            || ctx.interface.is_unit_cc(unit)
            || ctx.settings.coordinator.is_reserved(unit)
        {
            continue;
        }
        let threat = ctx.interface.get_unit_threat(unit, ctx.bot_handle);
        if best.is_none_or(|(_, min)| min - threat > 0.1) {
            best = Some((unit, threat));
        }
    }
    best.map(|(unit, _)| unit)
}

/// `tank assist` (the strategy's only trigger and action): when the group has attackers and the
/// tank's next mob — [`tank_target`] — is not its current target and is not already on it, the
/// tank switches to that mob. Holding the add is then the rotation's job: its `lose aggro` arm
/// taunts a mob that is on someone other than a tank. `Failure` when there is nothing to switch to.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `TankAssistTrigger::IsActive` + ChooseTargetActions.h `TankAssistAction` (`AttackAction` on
/// "tank target"), TankAssistStrategy.cpp (relevance 60).
pub(crate) fn tick_tank_assist<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(next) = tank_target(ctx) else {
        return BtResult::Failure;
    };
    let current = ctx.current_target();
    if current == Some(next) || ctx.interface.unit_current_target(next) == ctx.bot_handle {
        return BtResult::Failure;
    }
    let victim = ctx.interface.unit_current_target(next);
    if ctx.attack(next) {
        ctx.monitor(format_args!(
            "TARGET: TankAssist -> 0x{next:X} (on 0x{victim:X})"
        ));
        ctx.why(format_args!("taking 0x{next:X} off 0x{victim:X}"));
        return BtResult::Success;
    }
    BtResult::Failure
}

/// `target of attacker`: one of the bot's attackers has it as its victim. Read off the attackers, not
/// the bot's combat flag — a healer that only heals is not flagged in combat. upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `TargetOfAttacker::IsActive` ("attackers targeting me" not empty).
pub(crate) fn tick_target_of_attacker<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    ctx.attackers.iter().any(|&attacker| {
        ctx.interface.unit_current_target(attacker) == ctx.bot_handle
            && ctx.interface.unit_is_alive(attacker)
    })
}

/// `lose aggro`: the bot's current target is a mob whose victim is not the bot — and, for a tank,
/// not another tank either (that one holds it). upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `LoseAggroTrigger::IsActive` over AttackerCountValues.cpp `HasAggroValue::Calculate` (the
/// target's victim is the bot).
pub(crate) fn tick_lose_aggro<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    let Some(target) = ctx.current_target() else {
        return false;
    };
    if shared::ObjectGuid::from_raw(target).is_player() {
        // upstream: "Player targets don't have aggro" — `has aggro` is false and the tank's branch
        // only looks at a non-player target, so the trigger fires.
        return true;
    }
    let victim = ctx.interface.unit_current_target(target);
    if victim == ctx.bot_handle {
        return false;
    }
    if ctx.is_tank()
        && victim != 0
        && shared::ObjectGuid::from_raw(victim).is_player()
        && ctx.interface.group_get_role(victim).is_tank()
    {
        return false;
    }
    true
}

pub(crate) fn tick_assist_leader<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // Check shared GroupCoordination main_assist_target first — this is set
    // by commands (`@all assist {skull}`) and takes priority over everything.
    let coord_target = ctx
        .group_state
        .and_then(|gs| gs.coordination.main_assist_target)
        .filter(|&t| t != 0 && ctx.interface.is_attackable(t));
    if let Some(target) = coord_target {
        if ctx.current_target() == Some(target) {
            ctx.pending_target.set(Some(target));
            return BtResult::Success;
        }
        if ctx.engage(target) {
            ctx.monitor(format_args!(
                "TARGET: AssistLeader -> main_assist 0x{target:X}"
            ));
            return BtResult::Success;
        }
    }

    // Assist joins a FIGHT: the tank (like the master and any member below) counts only while it
    // is in combat with a target. A tank that has merely SELECTED a mob — inspecting it, marking it
    // before the pull — must not send the group in ahead of it. upstream: `AssistLeader`'s leader is
    // the one in combat; the pull is the tank's call.
    let tank = ctx.group_tank().filter(|&t| {
        t != ctx.bot_handle
            && ctx.interface.unit_in_combat(t)
            && ctx.interface.unit_current_target(t) != 0
    });
    // Find the best leader to assist: explicit tank > master > any group
    // member that is in combat and has a target.
    let members = ctx.group_members();
    let leader = tank
        .or_else(|| {
            // Prefer the master — but only when they are actually FIGHTING that target, the same
            // rule the group-member arm below already applies. Keying off the selection alone made
            // the party attack whatever the master merely clicked (a mob being inspected, a quest
            // giver, a passing critter): the "bots attack everything I target" report. Assist joins
            // a fight; an explicit `attack`/`pull` order is the way to send bots at a fresh target.
            ctx.master_guid.filter(|&m| {
                ctx.interface.unit_in_combat(m) && ctx.interface.unit_current_target(m) != 0
            })
        })
        .or_else(|| {
            // Any group member in combat with a target.
            members.iter().copied().find(|&h| {
                h != 0 && h != ctx.bot_handle && {
                    ctx.interface.unit_in_combat(h) && ctx.interface.unit_current_target(h) != 0
                }
            })
        });

    let leader_target = leader.and_then(|l| {
        let t = ctx.interface.unit_current_target(l);
        // Only assist on hostile targets — don't attack friendly units the
        // leader happens to have selected in their UI.
        if t != 0 && ctx.interface.is_attackable(t) {
            Some(t)
        } else {
            None
        }
    });

    if let Some(target) = leader_target {
        if ctx.current_target() == Some(target) {
            ctx.pending_target.set(Some(target));
            return BtResult::Success;
        }
        if ctx.engage(target) {
            ctx.monitor(format_args!(
                "TARGET: AssistLeader -> attack 0x{:X} (leader=0x{:X})",
                target,
                leader.unwrap_or(0),
            ));
            return BtResult::Success;
        }
        ctx.monitor(format_args!(
            "TARGET: AssistLeader -> attack(0x{target:X}) REFUSED by FFI",
        ));
    } else {
        ctx.monitor(format_args!(
            "TARGET: AssistLeader FAIL tank={:?} leader={:?} group_size={} (leader has no target)",
            tank.map(|t| format!("0x{t:X}")),
            leader.map(|l| format!("0x{l:X}")),
            ctx.group_size(),
        ));
    }
    BtResult::Failure
}
