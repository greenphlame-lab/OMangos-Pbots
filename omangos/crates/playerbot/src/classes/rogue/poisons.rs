//! Rogue weapon poisons: `Bt::ApplyPoisons`, run out of combat by the `rogue_poisons` behaviour
//! (`behaviours/maintenance/rogue_poisons.rs`).
//!
//! For each hand with a configured poison (`ctx.settings.class_prefs.as_rogue()`, default Instant
//! main hand / Deadly off hand) whose weapon carries no temporary enchant, the bot uses the best
//! rank of that poison it carries and is high enough level for on the weapon. One application per
//! tick (each is a three-second use). A main-hand poison is skipped while a shaman above level 32
//! shares the bot's party — Windfury would take that slot.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/rogue/RogueActions.h
//! (`ApplyPoisonAction::isUseful` / `Execute` / `isPossible`) and `RogueTriggers.h`
//! (`ApplyPoisonTrigger::IsActive`). Divergences: a weapon with any temporary enchant (a sharpening
//! stone, another poison) is left alone rather than re-poisoned — a human may have put it there; the
//! item cheat's spell-cast path is not ported (a bot without the item gets none); and the shaman
//! check reads the whole party, not the raid sub-group (the seam has no member sub-group).

use crate::bot::class_prefs::{PoisonKind, WeaponHand};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{ItemId, World};

/// `CLASS_SHAMAN`.
const CLASS_SHAMAN: u8 = 7;
/// Above this level a shaman's Windfury Totem claims the party's main hands. upstream:
/// `ApplyPoisonAction::isUseful`'s `member->GetLevel() > 32`.
const WINDFURY_LEVEL: u8 = 32;

/// `Bt::ApplyPoisons`.
pub fn tick_apply_poisons<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(prefs) = ctx.settings.class_prefs.as_rogue() else {
        return BtResult::Failure;
    };
    for (hand, kind) in [
        (WeaponHand::MainHand, prefs.mh),
        (WeaponHand::OffHand, prefs.oh),
    ] {
        let Some(kind) = kind else { continue };
        if ctx.interface.bot_weapon_enchanted(hand.slot_index()) {
            continue;
        }
        if hand == WeaponHand::MainHand && windfury_shaman_in_party(ctx) {
            continue;
        }
        let Some(poison) = best_poison_carried(ctx, kind) else {
            continue;
        };
        if ctx.interface.use_item_on_weapon(poison, hand.slot_index()) {
            return BtResult::Success;
        }
    }
    BtResult::Failure
}

/// The highest rank of `kind` in the bot's bags that it is high enough level to use. A rank whose
/// item template is unknown here is taken as usable (the use path re-checks the level).
fn best_poison_carried<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    kind: PoisonKind,
) -> Option<ItemId> {
    let level = u32::from(ctx.self_level());
    let carried = ctx.interface.bot_get_inventory();
    kind.items()
        .iter()
        .rev()
        .copied()
        .find(|&id| {
            carried
                .iter()
                .any(|item| item.item_id == id && item.count > 0)
                && crate::itempool::host::prototype(id)
                    .is_none_or(|proto| proto.required_level <= level)
        })
        .map(ItemId)
}

/// A shaman above level 32 in the bot's (non-raid) party. upstream: the `SameSubGroup` shaman loop
/// of `ApplyPoisonAction::isUseful` — without per-member sub-groups, a raid is not checked.
fn windfury_shaman_in_party<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    if ctx.interface.bot_is_raid_group() {
        return false;
    }
    let me = ctx.bot_handle;
    ctx.group_members().iter().any(|&member| {
        member != me
            && ctx.interface.unit_class(member) == CLASS_SHAMAN
            && ctx.interface.unit_level(member) > WINDFURY_LEVEL
    })
}
