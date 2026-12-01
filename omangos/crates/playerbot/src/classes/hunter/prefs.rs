/// Hunter player-configurable Aspect maintenance.
///
/// Reads `ctx.settings.class_prefs.as_hunter()`. If the configured Aspect
/// is not currently active on the bot, casts the highest-ranked version
/// the bot knows. Aspects are self-exclusive, so any previously active
/// Aspect is overwritten automatically.
///
/// Trap placement is not handled here — that happens inside the combat
/// rotation when a crowd-control target is selected. This tick handler
/// only maintains the always-on Aspect choice.
use crate::bot::class_prefs::HunterAspect;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

pub fn tick_maintain_hunter_aspect<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(prefs) = ctx.settings.class_prefs.as_hunter() else {
        return BtResult::Failure;
    };
    let Some(aspect) = prefs.aspect else {
        return BtResult::Failure;
    };
    let Some(spell) = best_known_rank(ctx, aspect) else {
        return BtResult::Failure;
    };
    if ctx.interface.has_aura(ctx.bot_handle, spell) {
        return BtResult::Failure;
    }
    if try_cast(ctx, spell) {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

fn best_known_rank<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    aspect: HunterAspect,
) -> Option<SpellId> {
    aspect
        .ranks()
        .iter()
        .rev()
        .copied()
        .find(|&spell| ctx.interface.knows_spell(spell))
}

fn try_cast<W: World + 'static>(ctx: &mut TickContext<'_, W>, spell: SpellId) -> bool {
    if ctx.gcd_active() {
        return false;
    }
    if ctx.timers.spell_on_cooldown(spell, ctx.server_time_ms) {
        return false;
    }
    if ctx.interface.cast_spell(spell, ctx.bot_handle) {
        ctx.note_spell_cast(spell);
        true
    } else {
        false
    }
}
