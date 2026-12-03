//! The class's combat rotation for the bot's spec (`classes/<class>/<spec>.rs`), preceded by any
//! user-saved custom rotation priority list (`.bot pol rot` from `SilvermoonBrain`).

use crate::Sel;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// `CREATURE_TYPE_HUMANOID`. upstream: SharedDefines.h.
const CREATURE_TYPE_HUMANOID: u8 = 7;

/// The `class_rotation` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "class_rotation",
        placements: &[(Tree::CombatRotation, 100)],
        build: |kit| {
            Node::new(Sel!(
                Bt::Custom(BehaviorLeaf {
                    label: "custom_rotation",
                    handler: tick_custom_rotation,
                    display_text: None,
                }),
                kit.rotation(),
            ))
        },
    }
}

/// Evaluates the user's saved custom rotation list (`SilvermoonBrain` Rotation pane) in priority
/// order. Casts the first ready spell whose ticked condition bits all hold; returns `Failure` so
/// the class's own rotation carries on whenever none is ready or the list is empty.
fn tick_custom_rotation<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.settings.custom_rotation.is_empty()
        || ctx.timers.gcd_remaining_ms(ctx.server_time_ms) > 0
    {
        return BtResult::Failure;
    }
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    let me = ctx.bot_handle;
    let target_hp_pct = {
        let max = ctx.interface.unit_max_health(target);
        if max > 0 {
            crate::num::f32_from_u32(ctx.interface.unit_health(target))
                / crate::num::f32_from_u32(max)
        } else {
            1.0
        }
    };
    let self_hp_pct = ctx.self_hp_pct();
    let target_casting = ctx.interface.unit_is_casting(target);
    let multi_attackers = ctx.attackers.len() >= 2;
    let target_humanoid = ctx.interface.unit_creature_type(target) == CREATURE_TYPE_HUMANOID;
    let combo_points = ctx.self_combo_points();

    for rule in &ctx.settings.custom_rotation {
        if rule.spell_id == 0 {
            continue;
        }
        let spell = SpellId(rule.spell_id);
        let c = rule.cond;
        if (c & 2) != 0 && target_hp_pct >= 0.20 {
            continue;
        }
        if (c & 4) != 0 && self_hp_pct >= 0.50 {
            continue;
        }
        if (c & 8) != 0 && target_hp_pct <= 0.90 {
            continue;
        }
        if (c & 32) != 0 && !target_casting {
            continue;
        }
        if (c & 64) != 0 && !multi_attackers {
            continue;
        }
        if (c & 128) != 0 && !target_humanoid {
            continue;
        }
        let req_cp = (c / 256) % 8;
        if req_cp > 0 && u32::from(combo_points) < req_cp {
            continue;
        }
        // Try enemy target first, then self (for buffs/defensives like Evasion/Slice and Dice).
        // `ready_to_cast` checks cooldowns, spell availability, range, and cost.
        let cast_target = if crate::engine::bt_nodes::ready_to_cast(ctx, spell, target) {
            if (c & 1) != 0 && ctx.interface.has_aura(target, spell) {
                continue;
            }
            target
        } else if crate::engine::bt_nodes::ready_to_cast(ctx, spell, me) {
            if (c & 1) != 0 && ctx.interface.has_aura(me, spell) {
                continue;
            }
            me
        } else {
            continue;
        };
        if ctx.interface.cast_spell(spell, cast_target) {
            ctx.note_spell_cast(spell);
            return BtResult::Success;
        }
    }
    BtResult::Failure
}
