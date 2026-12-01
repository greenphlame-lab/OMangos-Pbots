/// Group targeting utilities used by healer and tank specs.
use playerbot_world::{SpellId, UnitHandle, World};

use crate::engine::{
    bt_nodes::{BtNode, BtResult, action, cd_gate, gcd_gate, ready_to_cast},
    context::TickContext,
};

/// Find the group member (including self) with lowest HP% below `threshold`.
/// Returns None if everyone is above threshold or no group.
///
/// Skips targets that another bot in the group has already claimed for
/// healing (via the shared `ClaimTable`). This prevents double-heals in
/// raids where multiple healers evaluate the same tick.
pub fn find_heal_target<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    threshold: f32,
) -> Option<UnitHandle> {
    let mut best: Option<UnitHandle> = None;
    let mut best_pct = threshold;

    // Prioritize heal_priority[0] (main tank) — always heal tank first if injured.
    if let Some(gs) = ctx.group_state {
        let prio_target = gs.coordination.heal_priority[0];
        if prio_target != 0
            && prio_target != ctx.bot_handle
            && !ctx.is_heal_claimed_by_other(prio_target)
            && ctx.interface.unit_is_alive(prio_target)
            && ctx.interface.unit_max_health(prio_target) > 0
        {
            let pct = crate::num::f32_from_u32(ctx.interface.unit_health(prio_target))
                / crate::num::f32_from_u32(ctx.interface.unit_max_health(prio_target));
            if pct < threshold {
                return Some(prio_target);
            }
        }
    }

    // Check self (never skip self — always allowed to heal yourself)
    let self_pct = ctx.self_hp_pct();
    if self_pct < best_pct && ctx.bot_handle != 0 {
        best_pct = self_pct;
        best = Some(ctx.bot_handle);
    }

    // Check group members
    for h in ctx.group_members().iter().copied() {
        if h == 0 || h == ctx.bot_handle {
            continue;
        }
        // Skip targets already claimed by another healer (hard lock).
        if ctx.is_heal_claimed_by_other(h) {
            continue;
        }
        if !ctx.interface.unit_is_alive(h) || ctx.interface.unit_max_health(h) == 0 {
            continue;
        }
        let mut pct = crate::num::f32_from_u32(ctx.interface.unit_health(h))
            / crate::num::f32_from_u32(ctx.interface.unit_max_health(h));
        // Soft deprioritize: if other healers are already assigned to this
        // target (via HealAssignment tracking), inflate the apparent HP% so
        // uncovered targets are preferred. Each existing healer adds 20%.
        if let Some(gs) = ctx.group_state {
            let others = gs.healers_on_target(ctx.bot_handle, h, ctx.server_time_ms);
            pct += f32::from(others) * 0.20;
        }
        if pct < best_pct {
            best_pct = pct;
            best = Some(h);
        }
    }

    // The bot's own combat pet is a heal target too (a hunter/warlock heals its injured pet).
    // upstream: `PartyMemberToHeal` pushes the pet when `CanHealPet` (not a mini-pet) and it's hurt.
    let pet = ctx.interface.pet_handle();
    if pet != 0
        && !ctx.is_heal_claimed_by_other(pet)
        && ctx.interface.unit_is_alive(pet)
        && ctx.interface.unit_max_health(pet) > 0
    {
        let pct = crate::num::f32_from_u32(ctx.interface.unit_health(pet))
            / crate::num::f32_from_u32(ctx.interface.unit_max_health(pet));
        if pct < best_pct {
            best = Some(pet);
        }
    }

    best
}

/// Find a group member (not self) below `threshold`. Prioritises lowest HP.
/// Useful for "heal party member" when self is full.
///
/// Skips targets claimed by other healers (same as `find_heal_target`).
pub fn find_injured_party_member<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    threshold: f32,
) -> Option<UnitHandle> {
    let mut best: Option<UnitHandle> = None;
    let mut best_pct = threshold;

    for h in ctx.group_members().iter().copied() {
        if h == 0 || h == ctx.bot_handle {
            continue;
        }
        if ctx.is_heal_claimed_by_other(h) {
            continue;
        }
        if !ctx.interface.unit_is_alive(h) || ctx.interface.unit_max_health(h) == 0 {
            continue;
        }
        let mut pct = crate::num::f32_from_u32(ctx.interface.unit_health(h))
            / crate::num::f32_from_u32(ctx.interface.unit_max_health(h));
        // Soft deprioritize targets with existing healer assignments.
        if let Some(gs) = ctx.group_state {
            let others = gs.healers_on_target(ctx.bot_handle, h, ctx.server_time_ms);
            pct += f32::from(others) * 0.20;
        }
        if pct < best_pct {
            best_pct = pct;
            best = Some(h);
        }
    }
    best
}

/// True if any group member (including self) is below `threshold`.
pub fn any_group_member_below<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    threshold: f32,
) -> bool {
    find_heal_target(ctx, threshold).is_some()
}

/// True if any party member (not self) is below `threshold`.
pub fn any_party_member_below<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    threshold: f32,
) -> bool {
    find_injured_party_member(ctx, threshold).is_some()
}

/// Build a heal action: cast `spell_id` on the lowest-HP group member below `threshold`.
/// Wraps in GCD gate + cooldown gate.
#[must_use]
pub fn heal_action<W: World + 'static>(spell_id: SpellId, threshold: f32) -> Box<dyn BtNode<W>> {
    gcd_gate(cd_gate(
        spell_id,
        action(move |ctx: &mut TickContext<'_, W>| {
            if let Some(target) = find_heal_target(ctx, threshold) {
                if !ready_to_cast(ctx, spell_id, target) {
                    return BtResult::Failure;
                }
                if ctx.interface.cast_spell(spell_id, target) {
                    ctx.note_spell_cast(spell_id);
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            } else {
                BtResult::Failure
            }
        }),
    ))
}

/// Build a heal action that only targets party members (not self).
#[must_use]
pub fn heal_party_action<W: World + 'static>(
    spell_id: SpellId,
    threshold: f32,
) -> Box<dyn BtNode<W>> {
    gcd_gate(cd_gate(
        spell_id,
        action(move |ctx: &mut TickContext<'_, W>| {
            if let Some(target) = find_injured_party_member(ctx, threshold) {
                if !ready_to_cast(ctx, spell_id, target) {
                    return BtResult::Failure;
                }
                if ctx.interface.cast_spell(spell_id, target) {
                    ctx.note_spell_cast(spell_id);
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            } else {
                BtResult::Failure
            }
        }),
    ))
}

/// Build a self-buff action: cast `spell_id` on self if `check` returns true.
pub fn self_buff_action<W: World + 'static>(
    spell_id: SpellId,
    check: impl Fn(&TickContext<'_, W>) -> bool + Send + 'static,
) -> Box<dyn BtNode<W>> {
    gcd_gate(cd_gate(
        spell_id,
        action(move |ctx: &mut TickContext<'_, W>| {
            if !check(ctx) {
                return BtResult::Failure;
            }
            let me = ctx.bot_handle;
            if me == 0 {
                return BtResult::Failure;
            }
            if !ready_to_cast(ctx, spell_id, me) {
                return BtResult::Failure;
            }
            if ctx.interface.cast_spell(spell_id, me) {
                ctx.note_spell_cast(spell_id);
                BtResult::Success
            } else {
                BtResult::Failure
            }
        }),
    ))
}
