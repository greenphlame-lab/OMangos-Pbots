//! Player-to-player trade opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The `CMSG_*_TRADE` handlers a map runs off the opcode path (never on the 20 Hz tick): opening and
//! tearing down a trade window, placing/clearing items and gold, the accept handshake, the atomic
//! item + gold swap on completion, and the held trade-enchant bookkeeping. Grouped here as module
//! free functions over `&mut MapState` (the proven free-fn relocation pattern) — byte-identical
//! bodies, doc comments, and `upstream:` provenance tags carried unchanged. The pending-trade state
//! itself lives in [`InteractionState`](super::interaction_state::InteractionState).

use wire::server::trade as trade_wire;

use std::collections::HashMap;

use shared::ObjectGuid;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::{
    BACKPACK_END, BACKPACK_START, BUILTIN_BAG, ITEM_DYNFLAG_BINDED, MapData, MapState, distance_3d,
};
use crate::entities::{self, Entity, OwnedItem};
use crate::inventory;
use crate::inventory::InventoryResult;
use crate::trade;
use crate::update;

/// `CMSG_BEGIN_TRADE`: the prompted player confirms; both trade windows open.
/// upstream: `HandleBeginTradeOpcode`.
pub(crate) fn begin_trade(world: &mut MapState, player: ObjectGuid) {
    let Some(trade) = world.sim.interactions.trades.get(&player) else {
        return;
    };
    let trader = trade.trader;
    world.send_trade_refusal(trader, trade_wire::STATUS_OPEN_WINDOW);
    world.send_trade_refusal(player, trade_wire::STATUS_OPEN_WINDOW);
}

/// `CMSG_BUSY_TRADE` / `CMSG_IGNORE_TRADE`: the prompted player rejects the trade.
/// upstream: `HandleBusyTradeOpcode` / `HandleIgnoreTradeOpcode` (`Player::TradeCancel`).
pub(crate) fn reject_trade(world: &mut MapState, player: ObjectGuid, status: u32) {
    let status = trade_wire::trade_status(if status == u32::from(trade::REJECT_IGNORE) {
        trade_wire::STATUS_IGNORE_YOU
    } else {
        trade_wire::STATUS_BUSY
    });
    trade_cancel(world, player, status);
}

/// `CMSG_CANCEL_TRADE` (and the logout/death/leave paths): tears the trade down for both,
/// sending `status` to each participant. upstream: `Player::TradeCancel`.
pub(crate) fn trade_cancel(
    world: &mut MapState,
    player: ObjectGuid,
    status: (wire::ServerOpcode, Vec<u8>),
) {
    let Some(trade) = world.sim.interactions.trades.remove(&player) else {
        return;
    };
    let trader = trade.trader;
    world.sim.interactions.trades.remove(&trader);
    world.send_trade_status(player, status.clone());
    world.send_trade_status(trader, status);
}

/// Clears both sides' acceptance and tells each client to drop its checkmark, the way every
/// offer change does. upstream: the paired `SetAccepted(false)` in `SetItem`/`SetMoney`.
pub(crate) fn reset_trade_accept(world: &mut MapState, player: ObjectGuid) {
    let Some(trade) = world.sim.interactions.trades.get_mut(&player) else {
        return;
    };
    trade.accepted = false;
    let trader = trade.trader;
    if let Some(his) = world.sim.interactions.trades.get_mut(&trader) {
        his.accepted = false;
    }
    world.send_trade_refusal(player, trade_wire::STATUS_BACK_TO_TRADE);
    world.send_trade_refusal(trader, trade_wire::STATUS_BACK_TO_TRADE);
}

/// Pushes `owner`'s current offer to their partner's window (the partner always sees it with the
/// `self_player` flag set, as `SendUpdateTrade(true)` does). upstream: `TradeData::Update`.
pub(crate) fn push_trade_update(world: &MapState, owner: ObjectGuid) {
    let Some(trade) = world.sim.interactions.trades.get(&owner) else {
        return;
    };
    let (opcode, body) = trade::extended_update(true, trade, |item_guid| {
        trade_slot_info(world, owner, item_guid)
    });
    world.send_raw(trade.trader, opcode, body);
}

/// Pushes `owner`'s own offer back to their own window with the wire's `self_player=false`
/// flag — the self-update half of `TradeData::Update(false)`, sent so the caster sees the spell
/// applied to a non-traded slot in their own window. upstream: `SendUpdateTrade(false)`.
pub(crate) fn push_self_trade_update(world: &MapState, owner: ObjectGuid) {
    let Some(trade) = world.sim.interactions.trades.get(&owner) else {
        return;
    };
    let (opcode, body) = trade::extended_update(false, trade, |item_guid| {
        trade_slot_info(world, owner, item_guid)
    });
    world.send_raw(owner, opcode, body);
}

/// Holds `spell` on `caster`'s offer — the spell a `TARGET_FLAG_TRADE_ITEM` cast aimed at the
/// partner's will-not-be-traded slot, which runs only when the trade completes — or drops the held
/// spell with `0`. `cast_item` is the item the spell was used from (a sharpening stone, a poison),
/// `None` for a spell cast from the spellbook. Either way both checkmarks clear and both windows
/// refresh, unless nothing changed.
/// upstream: classic/src/game/Entities/Player.cpp `TradeData::SetSpell(spell_id, castItem)`
/// (:407-422 — the no-change early return, `SetAccepted(false)` on both sides, then
/// `Update(true)` / `Update(false)`).
pub(crate) fn set_trade_spell(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: u32,
    cast_item: Option<ObjectGuid>,
) {
    let Some(trade) = world.sim.interactions.trades.get_mut(&caster) else {
        return;
    };
    let cast_item = cast_item.filter(|_| spell != 0);
    if trade.spell == spell && trade.spell_cast_item == cast_item {
        return;
    }
    trade.spell = spell;
    trade.spell_cast_item = cast_item;
    reset_trade_accept(world, caster);
    // `SetSpell` updates both windows: the item owner (partner) and the caster's own. upstream:
    // the `Update(true)` then `Update(false)` pair.
    push_trade_update(world, caster);
    push_self_trade_update(world, caster);
}

/// The item a `TARGET_FLAG_TRADE_ITEM` cast names: the target block's item "guid" is the trade
/// SLOT number, read off the caster's PARTNER's offer. `None` outside a trade, for a slot number
/// past the window, or for an empty slot.
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::Update` (:225-230 —
/// `pTrade->GetTraderData()->GetItem(TradeSlots(m_itemTargetGUID.GetRawValue()))`).
pub(crate) fn trade_slot_item(
    world: &MapState,
    caster: ObjectGuid,
    slot: u64,
) -> Option<ObjectGuid> {
    let partner = world.sim.interactions.trades.get(&caster)?.trader;
    let slot = usize::try_from(slot).ok()?;
    world
        .sim
        .interactions
        .trades
        .get(&partner)?
        .items
        .get(slot)
        .copied()
        .flatten()
}

/// Whose bags `item` is in, for an item-targeted spell effect: the caster's own, or — the one
/// way a spell reaches someone else's item — the caster's trade partner's, when the item sits in
/// the partner's will-not-be-traded slot. upstream: `Item::GetOwner` in `EffectEnchantItemPerm` /
/// `EffectEnchantItemTmp` ("item can be in trade slot and have owner diff. from caster").
pub(crate) fn item_target_owner(
    world: &MapState,
    caster: ObjectGuid,
    item: ObjectGuid,
) -> Option<ObjectGuid> {
    let holds = |who: ObjectGuid| {
        matches!(world.sim.map.get(who), Some(Entity::Player(player))
            if player.items.iter().any(|owned| owned.guid == item))
    };
    if holds(caster) {
        return Some(caster);
    }
    let partner = world.sim.interactions.trades.get(&caster)?.trader;
    (trade_slot_item(world, caster, u64::from(trade::TRADE_SLOT_NONTRADED)) == Some(item)
        && holds(partner))
    .then_some(partner)
}

/// `Spell::CheckItems`' item-target arms for a spell aimed at the partner's trade slot — the
/// target item is someone else's, so the enchant arms refuse an own-item-only spell or a
/// soulbound enchant, and the disenchant arm refuses outright. `item` is the resolved target
/// (`None`: the slot is empty or the trade is gone).
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` — the
/// `SPELL_EFFECT_ENCHANT_ITEM` (:6665), `SPELL_EFFECT_ENCHANT_ITEM_TEMPORARY` (:6688) and
/// `SPELL_EFFECT_DISENCHANT` (:6710) cases.
pub(crate) fn trade_item_target_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &crate::spells::SpellTemplate,
    item: Option<ObjectGuid>,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// upstream: SharedDefines.h `SPELL_EFFECT_ENCHANT_ITEM`.
    const ENCHANT_ITEM: i32 = 53;
    /// upstream: SharedDefines.h `SPELL_EFFECT_ENCHANT_ITEM_TEMPORARY`.
    const ENCHANT_ITEM_TEMPORARY: i32 = 54;
    /// upstream: SharedDefines.h `SPELL_EFFECT_DISENCHANT`.
    const DISENCHANT: i32 = 99;
    /// upstream: SpellDefines.h `SPELL_ATTR_EX2_ENCHANT_OWN_ITEM_ONLY`.
    const SPELL_ATTR_EX2_ENCHANT_OWN_ITEM_ONLY: u32 = 0x0000_2000;
    /// upstream: Item.h `ENCHANTMENT_SOULBOUND`.
    const ENCHANTMENT_SOULBOUND: i32 = 0x01;
    // The item lives in the partner's bags; resolve it there.
    let item = item.and_then(|guid| {
        let owner = item_target_owner(world, caster, guid)?;
        match world.sim.map.get(owner) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .find(|owned| owned.guid == guid)
                .copied(),
            _ => None,
        }
    });
    for (&effect, &misc) in spell.effect.iter().zip(&spell.misc_value) {
        match effect {
            ENCHANT_ITEM | ENCHANT_ITEM_TEMPORARY => {
                let Some(item) = item else {
                    return Some(Reason::ITEM_GONE);
                };
                if effect == ENCHANT_ITEM {
                    let item_level = world
                        .sim
                        .loot_state
                        .store
                        .item_info(item.entry)
                        .map_or(0, |info| info.item_level);
                    if item_level < spell.base_level {
                        return Some(Reason::LOWLEVEL);
                    }
                }
                // `targetItem->GetOwner() != m_caster` always holds for a trade-slot target.
                if spell.attributes_ex2 & SPELL_ATTR_EX2_ENCHANT_OWN_ITEM_ONLY != 0 {
                    return Some(Reason::NOT_TRADEABLE);
                }
                match u32::try_from(misc)
                    .ok()
                    .and_then(|enchant| world.sim.dbc.enchant_flags(enchant))
                {
                    None => return Some(Reason::ERROR),
                    Some(flags) if flags & ENCHANTMENT_SOULBOUND != 0 => {
                        return Some(Reason::NOT_TRADEABLE);
                    }
                    Some(_) => {}
                }
            }
            // "prevent disenchanting in trade slot".
            DISENCHANT => return Some(Reason::CANT_BE_DISENCHANTED),
            _ => {}
        }
    }
    None
}

/// The accept-time re-check of `caster`'s held trade spell — the `CheckCast(true)` upstream runs
/// on the `TRIGGERED_FORCE_COSTS` spell before the trade goes through: the forced costs mean the
/// reagents and tools are checked again (they may have left the bags since the offer), counted
/// outside the bank and with a used-up cast item as one more of its own reagent, and the
/// item-target arms run against the partner's will-not-be-traded item. The cast aims at the
/// partner's item, so `IgnoreItemRequirements` does not excuse it.
/// upstream: classic/src/game/Trade/TradeHandler.cpp `HandleAcceptTradeOpcode` (:345) →
/// classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (the reagent and totem arms, :6558-6614).
fn held_trade_spell_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &crate::spells::SpellTemplate,
    item: ObjectGuid,
    cast_item: Option<&super::cast_state::ItemCast>,
) -> Option<(crate::spells::CastFailure, u32)> {
    if !matches!(world.sim.map.get(caster), Some(Entity::Player(_))) {
        return Some((crate::spells::CastFailure::ERROR, 0));
    }
    super::cast_state::reagent_or_totem_refusal(world, caster, spell, cast_item).or_else(|| {
        trade_item_target_refusal(world, caster, spell, Some(item)).map(|reason| (reason, 0))
    })
}

/// Validates `owner`'s held trade spell against the partner's will-not-be-traded item. On a
/// refusal the spell is dropped (which clears both checkmarks) and `false` stops the trade.
/// Returns the spell, its target and the item it is cast from to cast at completion, or `None` when
/// nothing is held.
/// upstream: the two "not accept if spell can't be casted now (cheating)" blocks of
/// `HandleAcceptTradeOpcode` (:324-394).
fn validate_held_trade_spell(
    world: &mut MapState,
    owner: ObjectGuid,
    partner_offer: &trade::TradeData,
) -> Result<Option<HeldTradeSpell>, ()> {
    let Some((spell_id, partner, cast_item)) = world
        .sim
        .interactions
        .trades
        .get(&owner)
        .map(|trade| (trade.spell, trade.trader, trade.spell_cast_item))
    else {
        return Ok(None);
    };
    if spell_id == 0 {
        return Ok(None);
    }
    // The partner's will-not-be-traded item, still in the partner's bags.
    let target = partner_offer
        .items
        .get(usize::from(trade::TRADE_SLOT_NONTRADED))
        .copied()
        .flatten()
        .filter(|&item| item_target_owner(world, owner, item) == Some(partner));
    let template = world.sim.spell_store.get(spell_id).cloned();
    // The item the spell is used from must still be in the caster's bags.
    let item = cast_item.map(|guid| held_cast_item(world, owner, guid, spell_id));
    let (Some(template), Some(target)) = (template, target) else {
        // `!spellEntry || !his_trade->GetItem(TRADE_SLOT_NONTRADED)`: dropped silently.
        set_trade_spell(world, owner, 0, None);
        return Err(());
    };
    // `my_trade->HasSpellCastItem() && !castItem`: dropped silently too.
    if item.is_some_and(|resolved| resolved.is_none()) {
        set_trade_spell(world, owner, 0, None);
        return Err(());
    }
    if let Some((reason, param1)) =
        held_trade_spell_refusal(world, owner, &template, target, item.flatten().as_ref())
    {
        super::cast_state::send_cast_failure(world, owner, spell_id, reason, param1);
        set_trade_spell(world, owner, 0, None);
        return Err(());
    }
    Ok(Some(HeldTradeSpell {
        spell: spell_id,
        target,
        item: item.flatten(),
    }))
}

/// A completed trade's held spell, ready to cast.
#[derive(Clone, Copy)]
struct HeldTradeSpell {
    /// The held spell.
    spell: u32,
    /// The partner's will-not-be-traded item it is aimed at.
    target: ObjectGuid,
    /// The item it is used from (charges, cooldown overrides), when it is an item's on-use spell.
    item: Option<super::cast_state::ItemCast>,
}

/// The [`ItemCast`](super::cast_state::ItemCast) for `owner`'s item `item_guid` casting its on-use
/// spell `spell` — `None` when the item has left `owner`'s bags (or no longer carries the spell).
/// upstream: `TradeData::GetSpellCastItem` (`m_player->GetItemByGuid(m_spellCastItem)`).
fn held_cast_item(
    world: &MapState,
    owner: ObjectGuid,
    item_guid: ObjectGuid,
    spell: u32,
) -> Option<super::cast_state::ItemCast> {
    let Some(Entity::Player(player)) = world.sim.map.get(owner) else {
        return None;
    };
    let entry = player
        .items
        .iter()
        .find(|item| item.guid == item_guid)?
        .entry;
    let use_spell = world
        .sim
        .item_store
        .get(entry)?
        .spells
        .iter()
        .find(|use_spell| use_spell.spell == spell)
        .copied()?;
    Some(super::cast_state::ItemCast {
        item: item_guid,
        base_charges: use_spell.charges,
    })
}

/// Casts a completed trade's held spell: triggered, but paying its costs, at the partner's
/// will-not-be-traded item — the effect handlers resolve that item's owner through
/// [`item_target_owner`], so this runs while the trade data still exists.
/// upstream: `new Spell(_player, spellEntry, TRIGGERED_OLD_TRIGGERED | TRIGGERED_FORCE_COSTS)` +
/// `SpellStart(&my_targets)` in `HandleAcceptTradeOpcode` (:340, :477).
fn cast_held_trade_spell(world: &mut MapState, caster: ObjectGuid, held: HeldTradeSpell) {
    let HeldTradeSpell {
        spell: spell_id,
        target: item,
        item: cast_item,
    } = held;
    if !matches!(world.sim.map.get(caster), Some(Entity::Player(_)))
        || world.sim.spell_store.get(spell_id).is_none()
    {
        return;
    }
    // Triggered, so never priced (`CheckCast` skips `CheckPower` for `m_IsTriggeredSpell` whatever
    // `TRIGGERED_FORCE_COSTS` says): the forced costs are the item ones, the reagents.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151-5153),
    // `Spell::IgnoreItemRequirements` (:6404-6431)
    world.sim.cast.next_force_costs = true;
    // `setTradeItemTarget`: the block names the will-not-be-traded slot and no unit.
    // upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::setTradeItemTarget` (:195-202)
    world.sim.cast.next_target_mask = Some(wire::server::spell_cast::TARGET_FLAG_TRADE_ITEM);
    super::cast_state::execute_cast(
        world,
        caster,
        spell_id,
        caster,
        0,
        cast_item,
        Some(item),
        true,
    );
    // Cleared again should the cast never have reached the body that takes it.
    world.sim.cast.next_force_costs = false;
}

/// Lays `spell`'s permanent enchant on `owner`'s `item` directly, with no cast: the bot paths
/// (a bot's own enchant template, a bot enchanter's scripted trade service) that settle reagents
/// themselves. `enchanter` is whose enchant the combat-log line names as the affiliation. A
/// player's trade-window enchant does NOT come here — it is a real held cast
/// ([`cast_held_trade_spell`]).
/// upstream: the enchant half of `Spell::EffectEnchantItemPerm`.
pub(crate) fn apply_trade_enchant(
    world: &mut MapState,
    owner: ObjectGuid,
    enchanter: ObjectGuid,
    spell: u32,
    item: Option<ObjectGuid>,
) {
    const ENCHANT_ITEM: i32 = 53;
    let (Some(item), true) = (item, spell != 0) else {
        return;
    };
    let enchant_id = world.sim.spell_store.get(spell).and_then(|template| {
        template
            .effect
            .iter()
            .zip(&template.misc_value)
            .find(|&(&effect, _)| effect == ENCHANT_ITEM)
            .and_then(|(_, &misc)| u32::try_from(misc).ok())
    });
    if let Some(enchant_id) = enchant_id.filter(|&id| id != 0) {
        world.set_permanent_enchant(owner, enchanter, item, enchant_id);
    }
}

/// Resolves the window display data for one of `owner`'s placed items. upstream: the
/// per-item fields `SendUpdateTrade` reads off the live `Item` and its prototype.
pub(crate) fn trade_slot_info(
    world: &MapState,
    owner: ObjectGuid,
    item_guid: ObjectGuid,
) -> Option<trade::TradeSlotInfo> {
    let Entity::Player(player) = world.sim.map.get(owner)? else {
        return None;
    };
    let item = player.items.iter().find(|item| item.guid == item_guid)?;
    let display_id = world
        .sim
        .loot_state
        .store
        .item_info(item.entry)
        .map_or(0, |info| info.display_id);
    Some(trade::TradeSlotInfo {
        entry: item.entry,
        display_id,
        count: item.count,
        // The charge count crosses the wire as a RAW reinterpret of the signed field, not a clamp:
        // a 20-use expendable consumable holds `-20`, which the client must receive as
        // `0xFFFFFFEC` — the same bytes `ITEM_FIELD_SPELL_CHARGES` carries in the item's own
        // update block, so the trade window and the tooltip agree on the sign. Clamping negatives
        // to `0` showed every expendable in the window as spent. upstream:
        // `data << uint32(item->GetSpellCharges())` (the auction packet spells the intent out in a
        // comment: `// item->charge FFFFFFF`).
        spell_charges: item.spell_charges.cast_unsigned(),
        max_durability: item.max_durability,
        durability: item.durability,
        enchantment: item.perm_enchant,
        random_properties_id: item.random_prop,
    })
}

/// Whether `item` (owned by `owner`) may currently change hands in a trade.
///
/// upstream: `Item::CanBeTraded` (`Entities/Item.cpp:797`). The reachable conditions in this
/// port: a bind-on-pickup (`bonding==1`) or quest (`bonding==4`) item is soulbound and never
/// trades — the same template gate mail/auction apply — and a bag may not trade while it is a
/// nested (bag-slot) container or still holds items. The other C++ rejections
/// (`CanUnequipItem`, the item being looted, `HasGeneratedLoot`, `IsBoundByEnchant`) key off
/// per-instance state this port does not yet model: there is no runtime "is being looted" or
/// "has generated loot" bit on [`OwnedItem`], and `CanUnequipItem` only ever fails here for the
/// already-covered bind cases, so they are intentionally not re-checked.
pub(crate) fn item_can_be_traded(world: &MapData, owner: ObjectGuid, item: &OwnedItem) -> bool {
    // Soulbound: a bound instance (BoE worn, BoU used) OR a template that binds on pickup /
    // quest (always bound the moment it is looted). upstream: Item::CanBeTraded → IsSoulBound.
    let bonding = world
        .loot_state
        .store
        .item_info(item.entry)
        .map_or(0, |info| info.bonding);
    if item.dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4 {
        return false;
    }
    // A bag may not trade while it sits in a bag slot or is non-empty. upstream: the
    // `IsBag() && (IsBagPos(GetPos()) || !IsEmpty())` arm.
    if item.container_slots > 0 {
        let in_bag_position = item.bag != BUILTIN_BAG
            || (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&item.slot);
        if in_bag_position {
            return false;
        }
        // Non-empty: an equipped bag's contents carry its own slot as their container `bag`.
        let non_empty = matches!(world.map.get(owner), Some(Entity::Player(p))
                if p.items.iter().any(|other| other.bag == item.slot));
        if non_empty {
            return false;
        }
    }
    true
}

/// `CMSG_SET_TRADE_ITEM`: places the item at inventory `(bag, slot)` into `trade_slot`.
/// upstream: `HandleSetTradeItemOpcode`.
pub(crate) fn set_trade_item(
    world: &mut MapState,
    player: ObjectGuid,
    trade_slot: u8,
    bag: u8,
    slot: u8,
) {
    if !world.sim.interactions.trades.contains_key(&player) {
        return;
    }
    if usize::from(trade_slot) >= trade::TRADE_SLOT_COUNT {
        world.send_trade_refusal(player, trade_wire::STATUS_TRADE_CANCELED);
        return;
    }
    let Some(Entity::Player(me)) = world.sim.map.get(player) else {
        return;
    };
    let item = me
        .items
        .iter()
        .find(|item| item.bag == bag && item.slot == slot)
        .copied();
    let Some(item) = item else {
        world.send_trade_refusal(player, trade_wire::STATUS_TRADE_CANCELED);
        return;
    };
    let item_guid = item.guid;
    // The non-traded slot (enchant target) skips the tradeability gate; every other slot
    // rejects a soulbound / non-empty-bag item. upstream: the
    // `tradeSlot != TRADE_SLOT_NONTRADED && !item->CanBeTraded()` arm.
    if trade_slot != trade::TRADE_SLOT_NONTRADED && !item_can_be_traded(&world.sim, player, &item) {
        world.send_trade_refusal(player, trade_wire::STATUS_TRADE_CANCELED);
        return;
    }
    // Reject placing one item into two slots (a client bug / cheat). upstream: `HasItem`.
    if world
        .sim
        .interactions
        .trades
        .get(&player)
        .is_some_and(|t| t.has_item(item_guid))
    {
        world.send_trade_refusal(player, trade_wire::STATUS_TRADE_CANCELED);
        return;
    }
    if let Some(cell) = world
        .sim
        .interactions
        .trades
        .get_mut(&player)
        .and_then(|t| t.items.get_mut(usize::from(trade_slot)))
    {
        *cell = Some(item_guid);
    }
    reset_trade_accept(world, player);
    push_trade_update(world, player);
    clear_trade_spells(world, player, trade_slot);
}

/// `CMSG_CLEAR_TRADE_ITEM`: empties a trade slot. upstream: `HandleClearTradeItemOpcode`.
pub(crate) fn clear_trade_item(world: &mut MapState, player: ObjectGuid, trade_slot: u8) {
    let cleared = world
        .sim
        .interactions
        .trades
        .get_mut(&player)
        .and_then(|t| t.items.get_mut(usize::from(trade_slot)))
        .is_some_and(|cell| cell.take().is_some());
    if !cleared {
        return;
    }
    reset_trade_accept(world, player);
    push_trade_update(world, player);
    clear_trade_spells(world, player, trade_slot);
}

/// Drops pending trade enchants when `player` changes an item: the partner's spell when it was
/// the non-traded slot (its enchant target just changed), then their own spell (a reagent may have
/// moved). Each goes through [`set_trade_spell`], so a held spell that is dropped also clears both
/// checkmarks and refreshes both windows; a side holding no spell is left alone.
/// upstream: classic/src/game/Entities/Player.cpp `TradeData::SetItem` (:399-404) — the
/// `GetTraderData()->SetSpell(0)` / `SetSpell(0)` pair, run after its own accept reset and update.
pub(crate) fn clear_trade_spells(world: &mut MapState, player: ObjectGuid, trade_slot: u8) {
    let partner = world
        .sim
        .interactions
        .trades
        .get(&player)
        .map(|trade| trade.trader);
    if trade_slot == trade::TRADE_SLOT_NONTRADED
        && let Some(partner) = partner
    {
        set_trade_spell(world, partner, 0, None);
    }
    set_trade_spell(world, player, 0, None);
}

/// `CMSG_SET_TRADE_GOLD`: sets the copper `player` is offering. upstream: `HandleSetTradeGold`
/// + `TradeData::SetMoney`.
pub(crate) fn set_trade_gold(world: &mut MapState, player: ObjectGuid, gold: u32) {
    if !world.sim.interactions.trades.contains_key(&player) {
        return;
    }
    let money = match world.sim.map.get(player) {
        Some(Entity::Player(me)) => me.money,
        _ => return,
    };
    if gold > money {
        world.send_trade_status(
            player,
            trade_wire::trade_status_close_window(
                u32::from(InventoryResult::NOT_ENOUGH_MONEY.get()),
                false,
                0,
            ),
        );
        return;
    }
    if let Some(trade) = world.sim.interactions.trades.get_mut(&player)
        && trade.money != gold
    {
        trade.money = gold;
        reset_trade_accept(world, player);
        push_trade_update(world, player);
    }
}

/// `CMSG_UNACCEPT_TRADE`: retracts `player`'s acceptance, dropping the partner's checkmark.
/// upstream: `HandleUnacceptTradeOpcode` (`SetAccepted(false, crosssend=true)`).
pub(crate) fn unaccept_trade(world: &mut MapState, player: ObjectGuid) {
    let Some(trade) = world.sim.interactions.trades.get_mut(&player) else {
        return;
    };
    trade.accepted = false;
    let trader = trade.trader;
    // crosssend: the partner is the one told to go back to trading.
    world.send_trade_refusal(trader, trade_wire::STATUS_BACK_TO_TRADE);
}

/// `CMSG_ACCEPT_TRADE`: `player` presses Accept. Re-validates range and money; once both sides
/// have accepted, runs the atomic swap. upstream: `HandleAcceptTradeOpcode`.
pub(crate) fn accept_trade(world: &mut MapState, player: ObjectGuid) {
    let Some(my_trade) = world.sim.interactions.trades.get(&player) else {
        return;
    };
    let trader = my_trade.trader;
    let (my_offer_money, his_offer_money) = match (
        world.sim.interactions.trades.get(&player),
        world.sim.interactions.trades.get(&trader),
    ) {
        (Some(mine), Some(his)) => (mine.money, his.money),
        _ => return,
    };
    // Accept is recorded before the checks so a failing check can cleanly undo it.
    if let Some(mine) = world.sim.interactions.trades.get_mut(&player) {
        mine.accepted = true;
    }
    // upstream Eluna: PLAYER_EVENT_ON_TRADE_ACCEPT — the player clicked Accept.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::TradeAccept {
            player,
            partner: trader,
        });
    let (my_money, his_money, in_range) =
        match (world.sim.map.get(player), world.sim.map.get(trader)) {
            (Some(Entity::Player(me)), Some(Entity::Player(other))) => (
                me.money,
                other.money,
                distance_3d(&me.position, &other.position) <= trade::TRADE_DISTANCE,
            ),
            _ => return,
        };
    if !in_range {
        world.send_trade_refusal(player, trade_wire::STATUS_TARGET_TO_FAR);
        if let Some(mine) = world.sim.interactions.trades.get_mut(&player) {
            mine.accepted = false;
        }
        return;
    }
    if my_offer_money > my_money {
        trade_close_window(world, player, false, InventoryResult::NOT_ENOUGH_MONEY);
        if let Some(mine) = world.sim.interactions.trades.get_mut(&player) {
            mine.accepted = false;
        }
        return;
    }
    if his_offer_money > his_money {
        trade_close_window(world, trader, false, InventoryResult::NOT_ENOUGH_MONEY);
        if let Some(his) = world.sim.interactions.trades.get_mut(&trader) {
            his.accepted = false;
        }
        return;
    }
    // Anti-cheat re-validation: every item still in either side's traded slots must remain
    // tradeable at accept time; if any now fails, cancel the trade. upstream: the
    // `CanBeTraded()` loop over both `my_trade`/`his_trade` at `TradeHandler.cpp:291-313`.
    if !traded_items_still_tradeable(world, player) || !traded_items_still_tradeable(world, trader)
    {
        world.send_trade_refusal(player, trade_wire::STATUS_TRADE_CANCELED);
        if let Some(mine) = world.sim.interactions.trades.get_mut(&player) {
            mine.accepted = false;
        }
        return;
    }
    let his_accepted = world
        .sim
        .interactions
        .trades
        .get(&trader)
        .is_some_and(|his| his.accepted);
    // The partner is told this player accepted (drives their "waiting"/checkmark state).
    world.send_trade_refusal(trader, trade_wire::STATUS_TRADE_ACCEPT);
    if his_accepted {
        complete_trade(world, player, trader);
    }
}

/// Sends a `CLOSE_WINDOW` trade status (the trade-blocking errors). upstream: the
/// `TRADE_STATUS_CLOSE_WINDOW` sends in the accept handler / `SetMoney`.
pub(crate) fn trade_close_window(
    world: &MapState,
    to: ObjectGuid,
    target_error: bool,
    result: InventoryResult,
) {
    world.send_trade_status(
        to,
        trade_wire::trade_status_close_window(u32::from(result.get()), target_error, 0),
    );
}

/// Both sides accepted and passed the money/range gates: store-check, then perform the atomic
/// item and gold exchange and close the windows. upstream: the body of `HandleAcceptTradeOpcode`
/// past the `his_trade->IsAccepted()` gate (`moveItems` + the `ModifyMoney` swap).
pub(crate) fn complete_trade(world: &mut MapState, player: ObjectGuid, trader: ObjectGuid) {
    let (Some(my_offer), Some(his_offer)) = (
        world.sim.interactions.trades.get(&player).cloned(),
        world.sim.interactions.trades.get(&trader).cloned(),
    ) else {
        return;
    };
    // Each side's held spell must still be castable — its reagents present, its target still in the
    // partner's will-not-be-traded slot — or the trade does not go through.
    let Ok(my_spell) = validate_held_trade_spell(world, player, &his_offer) else {
        return;
    };
    let Ok(his_spell) = validate_held_trade_spell(world, trader, &my_offer) else {
        return;
    };
    let my_items = resolve_traded_items(world, player, &my_offer);
    let his_items = resolve_traded_items(world, trader, &his_offer);
    let my_guids: Vec<ObjectGuid> = my_items.iter().map(|item| item.guid).collect();
    let his_guids: Vec<ObjectGuid> = his_items.iter().map(|item| item.guid).collect();
    // The accepting player must be able to store the trader's items across their FULL carry
    // inventory (backpack + equipped bags), and vice versa — each side's own outgoing items free
    // their slots first (the swap is simultaneous). upstream: the paired `CanStoreItems` checks.
    // The refusal carries the reason `CanStoreItems` returned — `CantCarryMoreOfThis` for a
    // `MaxCount` breach, `InventoryFull` for no room — not a blanket "inventory full".
    // upstream: `myCanCompleteInfo.Result` / `hisCanCompleteInfo.Result` are the raw results.
    if let Err(result) = can_store_traded_items(world, player, &his_items, &my_guids) {
        trade_close_window(world, trader, false, result);
        trade_close_window(world, player, true, result);
        reset_trade_accept(world, player);
        return;
    }
    if let Err(result) = can_store_traded_items(world, trader, &my_items, &his_guids) {
        trade_close_window(world, player, false, result);
        trade_close_window(world, trader, true, result);
        reset_trade_accept(world, player);
        return;
    }
    // Remove every traded item from both sides first, then store into the other — the way
    // upstream does (a slot a giver vacates can be the slot the receiver's incoming item lands
    // in). upstream: the remove loop, then `moveItems`.
    for item in &my_items {
        remove_traded_item(world, player, item);
    }
    for item in &his_items {
        remove_traded_item(world, trader, item);
    }
    // `GM.LogTrade`: every item a staff account hands over is written to the command log, so a GM
    // seeding items into the economy leaves a trail. Logged per item, from the giving side, before
    // it lands — exactly where upstream logs it.
    // upstream: classic/src/game/Trade/TradeHandler.cpp `HandleAcceptTradeOpcode` (:140-162)
    log_gm_trade(world, player, trader, &my_items);
    log_gm_trade(world, trader, player, &his_items);
    for item in &my_items {
        store_traded_item(world, trader, *item);
    }
    for item in &his_items {
        store_traded_item(world, player, *item);
    }
    apply_trade_money(world, player, trader, my_offer.money, his_offer.money);
    // Held spells: each side's spell is cast at the partner's non-traded slot item (which stayed
    // with that partner), while the trade data still names that item. upstream: the
    // `my_spell`/`his_spell` `SpellStart` calls.
    if let Some(held) = my_spell {
        cast_held_trade_spell(world, player, held);
    }
    if let Some(held) = his_spell {
        cast_held_trade_spell(world, trader, held);
    }
    world.sim.interactions.trades.remove(&player);
    world.sim.interactions.trades.remove(&trader);
    world.send_trade_refusal(player, trade_wire::STATUS_TRADE_COMPLETE);
    world.send_trade_refusal(trader, trade_wire::STATUS_TRADE_COMPLETE);
}

/// Writes one audit line per item a staff account is handing to another player, when `GM.LogTrade`
/// is on. A plain account logs nothing, and neither does a GM who is only *receiving*.
///
/// Upstream writes these to its separate command log (`sLog.outCommand`, the `GMLogFile`); this port
/// has no second log file, so they go to `tracing` at info under a `gm.trade` target, which a
/// deployment can route wherever it keeps its audit trail.
///
/// upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::HandleAcceptTradeOpcode`
/// (:140-146 and the mirrored :156-162)
fn log_gm_trade(world: &MapState, giver: ObjectGuid, receiver: ObjectGuid, items: &[OwnedItem]) {
    if items.is_empty() || !world.sim.config.gm.log_trade {
        return;
    }
    let Some(Entity::Player(giving)) = world.sim.map.get(giver) else {
        return;
    };
    if giving.gm_level == 0 {
        return;
    }
    let Some(Entity::Player(receiving)) = world.sim.map.get(receiver) else {
        return;
    };
    for item in items {
        tracing::info!(
            target: "gm.trade",
            gm = %giving.name,
            gm_account = giving.account_id,
            item_entry = item.entry,
            item_count = item.count,
            to = %receiving.name,
            to_account = receiving.account_id,
            "GM traded an item away"
        );
    }
}

/// Whether every item still placed in `owner`'s traded slots can currently be traded — the
/// accept-time anti-cheat re-check. A slot whose item has vanished is treated as null (passes),
/// matching `GetItem` returning null. upstream: the per-side `CanBeTraded` loop in
/// `HandleAcceptTradeOpcode`.
pub(crate) fn traded_items_still_tradeable(world: &MapState, owner: ObjectGuid) -> bool {
    let Some(offer) = world.sim.interactions.trades.get(&owner) else {
        return true;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(owner) else {
        return true;
    };
    offer.traded_items().all(|guid| {
        player
            .items
            .iter()
            .find(|item| item.guid == guid)
            .is_none_or(|item| item_can_be_traded(&world.sim, owner, item))
    })
}

/// Resolves the traded-slot item guids of `offer` to the live items still in `owner`'s
/// inventory (a since-vanished item is silently dropped, the way `GetItem` returns null).
pub(crate) fn resolve_traded_items(
    world: &MapState,
    owner: ObjectGuid,
    offer: &trade::TradeData,
) -> Vec<OwnedItem> {
    let Some(Entity::Player(player)) = world.sim.map.get(owner) else {
        return Vec::new();
    };
    offer
        .traded_items()
        .filter_map(|guid| player.items.iter().find(|item| item.guid == guid).copied())
        .collect()
}

/// Whether `receiver` can store every item in `incoming`: first the item's own **`MaxCount`** carry
/// limit, then room across their FULL carry inventory — the backpack *and* every equipped bag —
/// merging onto existing partial stacks first, and counting the slots that their own outgoing
/// `freed` trade items are about to vacate (the swap is simultaneous).
///
/// The `MaxCount` half is what stops a trade from putting a second Aqual Quintessence (17333,
/// `MaxCount` 1) in a bag: upstream runs `CanTakeMoreSimilarItems(pItem)` on every incoming item
/// *before* it looks for a slot, and the port ran only the slot arithmetic — so every unique item in
/// the game could be duplicated by handing a second copy across a trade window. It is the one grant
/// path into a player's bags that had no cap gate at all (in-game report 89).
///
/// A full backpack with room in a bag is NOT full: `store_traded_item` places via `first_free_slot`,
/// which scans the backpack then the equipped bags, so the capacity gate must scan the same space or
/// a valid trade is wrongly rejected with `InventoryFull`. Mirrors the questgiver reward
/// capacity pre-check.
///
/// NAMED DIVERGENCE: upstream tests each incoming item against the receiver's *pre-trade* inventory,
/// so two copies of a `MaxCount` 1 item handed over in one window both pass and the cap is breached
/// anyway. This port accumulates what the trade has already granted, so the second copy is refused
/// — documented as U40 in `docs/porting/UPSTREAM_BUGS.md`. It can only trigger from an
/// already-over-cap giver, which is exactly the state being cleaned up.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanStoreItems` (:9198) — the
/// `InventoryResult res = CanTakeMoreSimilarItems(pItem); if (res != EQUIP_ERR_OK) return res;` at
/// :9273, ahead of the stack-merge and free-slot search; vmangos Player.cpp:9648 is the same line.
pub(crate) fn can_store_traded_items(
    world: &MapState,
    receiver: ObjectGuid,
    incoming: &[OwnedItem],
    freed: &[ObjectGuid],
) -> Result<(), InventoryResult> {
    let Some(Entity::Player(player)) = world.sim.map.get(receiver) else {
        return Err(InventoryResult::INVENTORY_FULL);
    };
    // `CanTakeMoreSimilarItems` per incoming item, before any slot is looked for. `granted` carries
    // what earlier items in this same trade already added (the named divergence above).
    let mut granted: HashMap<u32, u32> = HashMap::new();
    for item in incoming {
        let count = item.count.max(1);
        let already = granted.get(&item.entry).copied().unwrap_or(0);
        // The receiver does not hold the incoming instance, so upstream's `pItem` exclusion has
        // nothing to skip here.
        if inventory::similar_item_overflow(
            player,
            item.entry,
            count + already,
            item.max_count,
            None,
        ) > 0
        {
            return Err(InventoryResult::CANT_CARRY_MORE_OF_THIS);
        }
        *granted.entry(item.entry).or_default() += count;
    }
    if carry_slots_fit(&player.items, incoming, freed, |entry| {
        world
            .sim
            .loot_state
            .store
            .item_info(entry)
            .map_or(1, |info| info.stack_size.max(1))
    }) {
        Ok(())
    } else {
        Err(InventoryResult::INVENTORY_FULL)
    }
}

/// The pure slot arithmetic behind [`can_store_traded_items`], over a raw item list and a
/// stack-size lookup so it can be unit-tested without a [`MapState`]: whether `incoming` fits into
/// the free carry slots of `items` (backpack + every equipped bag), after merging onto existing
/// partial stacks and reclaiming the slots the `freed` outgoing items vacate.
fn carry_slots_fit(
    items: &[OwnedItem],
    incoming: &[OwnedItem],
    freed: &[ObjectGuid],
    stack_size_of: impl Fn(u32) -> u32,
) -> bool {
    // A slot occupied by one of the receiver's own outgoing items is free again after the swap.
    let vacated = |item: &OwnedItem| freed.contains(&item.guid);
    let taken = |bag: u8, slot: u8| {
        items
            .iter()
            .any(|item| item.bag == bag && item.slot == slot && !vacated(item))
    };
    // An item counts toward stack-merge capacity only while it sits in a carry slot — the backpack
    // or inside an equipped bag — and only if it is not itself leaving in the trade.
    let in_carry = |item: &OwnedItem| {
        (item.bag == BUILTIN_BAG && (BACKPACK_START..BACKPACK_END).contains(&item.slot))
            || (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&item.bag)
    };
    let backpack_free = (BACKPACK_START..BACKPACK_END)
        .filter(|&slot| !taken(BUILTIN_BAG, slot))
        .count();
    let bag_free: usize = items
        .iter()
        .filter(|item| {
            item.bag == BUILTIN_BAG
                && item.container_slots > 0
                && (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&item.slot)
        })
        .map(|bag| {
            (0..bag.container_slots)
                .filter(|&slot| !taken(bag.slot, slot))
                .count()
        })
        .sum();
    let free_slots = backpack_free + bag_free;
    let mut slots_needed = 0_usize;
    // Merge room an earlier incoming item of the same entry already filled: two stacks handed over
    // in one window share the receiver's partial stacks, they do not each get the full room. The
    // store step fills those stacks in order, so a check that counted the room twice would pass a
    // trade whose second stack then has nowhere to go. upstream: `CanStoreItems` keeps one running
    // per-slot count table (`inv_slot_items` / `inv_bags`) across every item it checks.
    let mut merge_used: HashMap<u32, u32> = HashMap::new();
    for item in incoming {
        let stack_size = stack_size_of(item.entry);
        let existing_capacity: u32 = items
            .iter()
            .filter(|owned| owned.entry == item.entry && in_carry(owned) && !vacated(owned))
            .map(|owned| stack_size.saturating_sub(owned.count))
            .sum();
        let used = merge_used.entry(item.entry).or_default();
        let merged = item.count.min(existing_capacity.saturating_sub(*used));
        *used += merged;
        slots_needed += (item.count - merged).div_ceil(stack_size) as usize;
    }
    free_slots >= slots_needed
}

/// Removes a traded `item` from the giver's inventory (the client destroy + slot clear); the
/// instance itself is re-homed or destroyed by [`store_traded_item`]. upstream:
/// `Player::MoveItemFromInventory`.
pub(crate) fn remove_traded_item(world: &mut MapState, from: ObjectGuid, item: &OwnedItem) {
    if let Some(Entity::Player(giver)) = world.sim.map.get_mut(from) {
        giver.items.retain(|owned| owned.guid != item.guid);
    }
    world.send_destroy(from, item.guid);
    if item.bag == BUILTIN_BAG {
        match update::inv_slot_clear(from, item.slot) {
            Ok((opcode, body)) => world.send_raw(from, opcode, body),
            Err(err) => tracing::error!(?err, "could not build slot clear"),
        }
        if item.slot <= inventory::LAST_EQUIPMENT_SLOT {
            world.refresh_gear(from, &[item.slot]);
        }
    }
}

/// Stores an already-removed traded `item` into `to`'s carry space: merges onto existing partial
/// stacks of the same entry first — in the backpack, then inside the equipped bags — (deleting the
/// now-empty incoming instance), then places any remainder in the first free slot. upstream: `Player::MoveItemToInventory` via `CanStoreItem`
/// (the merge-then-free-slot path).
pub(crate) fn store_traded_item(world: &mut MapState, to: ObjectGuid, item: OwnedItem) {
    // A traded item always announces itself in chat ("You receive item").
    let show = true;
    let stack_size = world
        .sim
        .loot_state
        .store
        .item_info(item.entry)
        .map_or(1, |info| info.stack_size);
    let mut remaining = item.count;
    // Merge onto existing partial stacks of the same entry across the whole carry space — the
    // backpack first, then the contents of each equipped bag in bag-slot order — the same space
    // `carry_slots_fit` counted as merge capacity, so a trade that passed the check is always
    // stored. upstream: `Player::_CanStoreItem`'s merge pass, `_CanStoreItem_InInventorySlots(
    // INVENTORY_SLOT_ITEM_START, INVENTORY_SLOT_ITEM_END, ..., merge=true)` then
    // `_CanStoreItem_InBag(i, ..., merge=true)` for `INVENTORY_SLOT_BAG_START..END`.
    if stack_size > 1 {
        let mut targets: Vec<(u8, u8, ObjectGuid, u32)> = match world.sim.map.get(to) {
            Some(Entity::Player(receiver)) => receiver
                .items
                .iter()
                .filter(|owned| {
                    let in_carry = (owned.bag == BUILTIN_BAG
                        && (BACKPACK_START..BACKPACK_END).contains(&owned.slot))
                        || (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT)
                            .contains(&owned.bag);
                    in_carry && owned.entry == item.entry && owned.count < stack_size
                })
                .map(|owned| (owned.bag, owned.slot, owned.guid, owned.count))
                .collect(),
            _ => Vec::new(),
        };
        // `BUILTIN_BAG` (255) is the backpack and is searched first; the equipped bags follow in
        // ascending bag slot.
        targets.sort_by_key(|&(bag, slot, _, _)| (bag != BUILTIN_BAG, bag, slot));
        for (stack_bag, _, stack_guid, count) in targets {
            if remaining == 0 {
                break;
            }
            let moved = remaining.min(stack_size - count);
            let new_count = count + moved;
            remaining -= moved;
            if let Some(Entity::Player(receiver)) = world.sim.map.get_mut(to)
                && let Some(stack) = receiver.items.iter_mut().find(|s| s.guid == stack_guid)
            {
                stack.count = new_count;
            }
            let (opcode, body) = update::stack_count_update(stack_guid, new_count);
            world.send_raw(to, opcode, body);
            // The push names the container the merged stack sits in. upstream:
            // `SendNewItem`'s `uint8(item->GetBagSlot())`, slot `-1` for a partial-count merge.
            let (opcode, body) =
                update::item_push(to, stack_bag, u32::MAX, item.entry, moved, show);
            world.send_raw(to, opcode, body);
            let (pool, guid) = (world.sim.pool.clone(), stack_guid.counter());
            crate::persist::submit(u64::from(guid), async move {
                if let Err(err) = entities::save_stack_count(&pool, guid, new_count).await {
                    tracing::error!(?err, "could not persist merged trade stack");
                }
            });
        }
    }
    world.quest_item_gained(to, item.entry, item.count);
    if remaining == 0 {
        // Fully merged: the incoming instance is gone.
        let (pool, guid) = (world.sim.pool.clone(), item.guid.counter());
        crate::persist::submit(u64::from(guid), async move {
            if let Err(err) = entities::delete_item(&pool, guid).await {
                tracing::error!(?err, "could not delete fully-merged trade item");
            }
        });
        return;
    }
    // Place the remainder as the moved instance in the first free slot — the backpack, then an
    // equipped bag (so a full backpack still receives the trade when a bag has room).
    let Some((dst_bag, dst_slot)) = world.first_free_slot(to) else {
        tracing::error!(
            ?to,
            "no free slot for a traded item after the can-store check"
        );
        return;
    };
    let mut received = item;
    received.bag = dst_bag;
    received.slot = dst_slot;
    received.count = remaining;
    if let Some(Entity::Player(receiver)) = world.sim.map.get_mut(to) {
        receiver.items.push(received);
    }
    // Trade is the one item-receipt path that pushes straight into the receiver's bags instead of
    // going through `finish_loot_store`, so it bumps the bot's inventory version itself — the
    // event-driven equip trigger (a traded-up weapon should equip once, like looted gear).
    // See docs/design/bot-event-driven-brain.md §8–9 Round 1.
    world.sim.note_bot_item_received(to, received.entry);
    world.send_new_item(to, &received);
    // upstream: `Player::_StoreItem` → `Player::AddItemDurations` → `Item::SendTimeUpdate`.
    world.send_stored_item_time(to, received.guid);
    let (opcode, body) = update::item_push(
        to,
        dst_bag,
        u32::from(dst_slot),
        received.entry,
        remaining,
        show,
    );
    world.send_raw(to, opcode, body);
    let (pool, item_guid, new_owner) = (world.sim.pool.clone(), item.guid.counter(), to.counter());
    let count = remaining;
    // Key by the receiver: the placement INSERT lands in the receiver's bags, so this orders it
    // within the receiver's inventory write-stream (the PK-collision risk is on that side). The
    // giver-side unplace is part of `transfer_item`'s own transaction; a same-tick reuse of the
    // giver's vacated slot is the one cross-owner case a single key can't also order.
    crate::persist::submit(u64::from(new_owner), async move {
        if let Err(err) =
            entities::transfer_item(&pool, item_guid, new_owner, dst_bag, dst_slot).await
        {
            tracing::error!(item_guid, new_owner, ?err, "could not persist traded item");
        }
        if let Err(err) = entities::save_stack_count(&pool, item_guid, count).await {
            tracing::error!(item_guid, ?err, "could not persist traded item count");
        }
    });
}

/// Applies the two-way gold swap and persists both balances. upstream: the four `ModifyMoney`
/// calls at the end of `HandleAcceptTradeOpcode`.
pub(crate) fn apply_trade_money(
    world: &mut MapState,
    player: ObjectGuid,
    trader: ObjectGuid,
    my_money: u32,
    his_money: u32,
) {
    for (who, give, take) in [(player, my_money, his_money), (trader, his_money, my_money)] {
        // Each party's net change runs through the money funnel (coinage update + persist +
        // on-money-change). upstream: the two `ModifyMoney` calls at the end of HandleAcceptTrade.
        world.change_money(who, i64::from(take) - i64::from(give));
    }
}

#[cfg(test)]
mod tests {
    use super::{InventoryResult, can_store_traded_items, carry_slots_fit};
    use crate::entities::OwnedItem;
    use crate::inventory::{BACKPACK_END, BACKPACK_START, BUILTIN_BAG};

    /// A backpack item of `entry`×`count` in backpack `slot`, at a distinct item guid.
    fn backpack_item(guid: u32, slot: u8, entry: u32, count: u32) -> OwnedItem {
        let mut item = OwnedItem::test_dummy(guid);
        item.bag = BUILTIN_BAG;
        item.slot = slot;
        item.entry = entry;
        item.count = count;
        item
    }

    /// A `size`-slot bag equipped in bag-slot `bag_slot` (the container itself).
    fn equipped_bag(guid: u32, bag_slot: u8, size: u8) -> OwnedItem {
        let mut bag = OwnedItem::test_dummy(guid);
        bag.bag = BUILTIN_BAG;
        bag.slot = bag_slot;
        bag.container_slots = size;
        bag
    }

    /// The whole 16-slot backpack filled with distinct junk (each entry unique so nothing stacks).
    fn full_backpack() -> Vec<OwnedItem> {
        (BACKPACK_START..BACKPACK_END)
            .map(|slot| backpack_item(1000 + u32::from(slot), slot, 1000 + u32::from(slot), 1))
            .collect()
    }

    // Each incoming item is non-stackable unless the test says otherwise.
    fn non_stacking(_entry: u32) -> u32 {
        1
    }

    /// Aqual Quintessence — `item_template.maxcount` 1, and the item in-game report 89 was found
    /// held twice.
    const UNIQUE_ENTRY: u32 = 17333;

    /// One copy of a `MaxCount`-`cap` item, in backpack slot `slot`.
    fn capped_item(guid: u32, slot: u8, entry: u32, cap: u32) -> OwnedItem {
        let mut item = backpack_item(guid, slot, entry, 1);
        item.max_count = cap;
        item
    }

    /// A trade may not put a second copy of a `MaxCount` 1 item into a bag. The trade window was
    /// the one grant path into a player's inventory with **no** cap gate at all — it checked only
    /// that a slot was free — so every unique item in the game could be duplicated by handing a
    /// second copy across it. This is the origin the "inventory is full" symptom of report 89
    /// needed: the message itself is upstream-faithful once two copies are already held.
    ///
    /// The refusal is pinned by its BYTE value: `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS` is 17, not the
    /// blanket `EQUIP_ERR_INVENTORY_FULL` (50) the port used to answer every store failure with.
    ///
    /// Mutation-checked: dropping the `similar_item_overflow` loop from `can_store_traded_items`
    /// fails this test alone.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanStoreItems` (:9273) /
    /// vmangos Player.cpp:9648 — `CanTakeMoreSimilarItems(pItem)` per incoming item
    #[tokio::test]
    async fn a_trade_cannot_hand_over_a_second_copy_of_a_unique_item() {
        // Arrange: the receiver already holds one, with the whole rest of the backpack free.
        let mut fixture = crate::world::harness::TestMap::new();
        let held = capped_item(1, BACKPACK_START, UNIQUE_ENTRY, 1);
        let receiver = fixture.spawn_player(|player| player.items.push(held));
        let incoming = [capped_item(2, 0, UNIQUE_ENTRY, 1)];

        // Act
        let refusal = can_store_traded_items(fixture.map(), receiver, &incoming, &[]);

        // Assert
        assert_eq!(
            refusal.err().map(InventoryResult::get),
            Some(17),
            "a second copy is refused with EQUIP_ERR_CANT_CARRY_MORE_OF_THIS (17)"
        );
        assert_ne!(
            InventoryResult::CANT_CARRY_MORE_OF_THIS.get(),
            InventoryResult::INVENTORY_FULL.get(),
            "the two codes are distinct on the wire (17 vs 50)"
        );
    }

    /// The counterpart that keeps the gate honest: the very same item goes through when the
    /// receiver holds none, and an uncapped item (`MaxCount` 0 — upstream's "no maximum") is never
    /// gated at all. A cap check that refused everything would pass the test above on its own.
    #[tokio::test]
    async fn the_cap_gate_still_lets_a_first_copy_and_every_uncapped_item_through() {
        // Arrange: an empty-handed receiver.
        let mut fixture = crate::world::harness::TestMap::new();
        let receiver = fixture.spawn_player(|_| {});

        // Act / Assert: the first copy of the unique item, then a stack of an uncapped one.
        assert!(
            can_store_traded_items(
                fixture.map(),
                receiver,
                &[capped_item(2, 0, UNIQUE_ENTRY, 1)],
                &[]
            )
            .is_ok(),
            "the first copy of a unique item is a normal trade"
        );
        assert!(
            can_store_traded_items(fixture.map(), receiver, &[capped_item(3, 0, 2589, 0)], &[])
                .is_ok(),
            "MaxCount 0 is upstream's 'no maximum' and must not gate anything"
        );
    }

    #[test]
    fn a_full_backpack_with_an_empty_equipped_bag_still_accepts_a_trade() {
        // The reported bug: backpack full, but an equipped bag has room. The item lands in the bag,
        // so the trade must NOT be rejected as InventoryFull.
        let mut items = full_backpack();
        items.push(equipped_bag(2000, 19, 4));
        let incoming = [backpack_item(3000, 0, 42, 1)];

        assert!(carry_slots_fit(&items, &incoming, &[], non_stacking));
    }

    #[test]
    fn a_full_backpack_and_full_bags_rejects_the_trade() {
        let mut items = full_backpack();
        items.push(equipped_bag(2000, 19, 2));
        // Fill both slots of the equipped bag (items inside carry bag == the bag's slot).
        items.push({
            let mut i = backpack_item(2100, 0, 2100, 1);
            i.bag = 19;
            i
        });
        items.push({
            let mut i = backpack_item(2101, 1, 2101, 1);
            i.bag = 19;
            i
        });
        let incoming = [backpack_item(3000, 0, 42, 1)];

        assert!(!carry_slots_fit(&items, &incoming, &[], non_stacking));
    }

    #[test]
    fn a_stackable_item_merges_onto_a_partial_stack_needing_no_free_slot() {
        // Backpack full, no bags, but one slot holds a partial stack of the incoming entry.
        let mut items = full_backpack();
        // Replace one junk slot with a partial stack of entry 42 (5 of a 20-stack).
        *items.first_mut().expect("full backpack is non-empty") =
            backpack_item(1000, BACKPACK_START, 42, 5);
        let incoming = [backpack_item(3000, 0, 42, 10)];

        // 10 more of a 20-stack with 15 free stack capacity → merges, no new slot needed.
        assert!(carry_slots_fit(&items, &incoming, &[], |entry| {
            if entry == 42 { 20 } else { 1 }
        }));
    }

    /// A traded stack whose only room is a partial stack INSIDE an equipped bag lands on that
    /// stack. The space check already counted bag stacks as merge capacity, but the store step
    /// merged onto backpack stacks only, found no free slot for the remainder and dropped the
    /// items after they had been taken from the giver.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_CanStoreItem` (:9031-9103) — the
    /// merge pass runs over `INVENTORY_SLOT_ITEM_START..END` and then `_CanStoreItem_InBag(i, ...,
    /// merge=true)` for every bag; `CanStoreItems` and `moveItems` → `MoveItemToInventory` use the
    /// same plan, so a trade that passes the check is always stored.
    #[tokio::test]
    async fn a_traded_stack_merges_onto_a_partial_stack_inside_a_bag() {
        // Arrange: Linen Cloth (stack 20). Backpack full of junk, one full 6-slot bag whose first
        // slot holds Linen Cloth x10.
        const LINEN: u32 = 2589;
        let mut fixture = crate::world::harness::TestMap::new().with_stackable_items([(LINEN, 20)]);
        let receiver = fixture.spawn_player(|player| {
            player.items.extend(full_backpack());
            player.items.push(equipped_bag(2000, 19, 6));
            for slot in 0..6 {
                let mut inside =
                    backpack_item(2100 + u32::from(slot), slot, 2100 + u32::from(slot), 1);
                inside.bag = 19;
                if slot == 0 {
                    inside.entry = LINEN;
                    inside.count = 10;
                }
                player.items.push(inside);
            }
        });
        let incoming = backpack_item(3000, 0, LINEN, 5);
        assert!(
            can_store_traded_items(fixture.map(), receiver, &[incoming], &[]).is_ok(),
            "the space check counts the bag stack's 10 free places"
        );

        // Act
        super::store_traded_item(fixture.map(), receiver, incoming);

        // Assert: all 15 cloth are held, on the bag stack.
        let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get(receiver)
        else {
            panic!("the receiver is on the map");
        };
        let held: u32 = player
            .items
            .iter()
            .filter(|item| item.entry == LINEN)
            .map(|item| item.count)
            .sum();
        assert_eq!(held, 15, "the 5 traded cloth merged onto the bag stack");
        assert!(
            player.items.iter().any(|item| item.entry == LINEN
                && item.bag == 19
                && item.slot == 0
                && item.count == 15),
            "the bag stack itself grew to 15"
        );
    }

    /// Two incoming stacks of one entry share the receiver's partial-stack room rather than each
    /// counting all of it: 8 + 8 cloth onto a stack with 10 places left needs a free slot for the
    /// last 6, and a full backpack has none.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanStoreItems` (:9198) — one running
    /// `inv_slot_items` / `inv_bags` count table across every item checked.
    #[test]
    fn two_incoming_stacks_share_one_partial_stacks_room() {
        let mut items = full_backpack();
        *items.first_mut().expect("full backpack is non-empty") =
            backpack_item(1000, BACKPACK_START, 42, 10);
        let incoming = [backpack_item(3000, 0, 42, 8), backpack_item(3001, 0, 42, 8)];

        assert!(!carry_slots_fit(&items, &incoming, &[], |entry| {
            if entry == 42 { 20 } else { 1 }
        }));
    }

    #[test]
    fn the_receivers_own_outgoing_item_frees_its_slot() {
        // Backpack full, no bags, but the receiver is trading one of its own items away — that
        // slot is vacated in the simultaneous swap, so the incoming item fits.
        let items = full_backpack();
        let outgoing = items.first().expect("full backpack is non-empty").guid;
        let incoming = [backpack_item(3000, 0, 42, 1)];

        assert!(carry_slots_fit(
            &items,
            &incoming,
            &[outgoing],
            non_stacking
        ));
    }

    /// Enchant Bracer - Minor Stamina's shape: one `SPELL_EFFECT_ENCHANT_ITEM` (53) laying
    /// [`TRADE_ENCHANT_ID`], costing [`TRADE_DUST`]×1.
    const TRADE_ENCHANT_SPELL: u32 = 7457;
    const TRADE_ENCHANT_ID: u32 = 66;
    const TRADE_DUST: u32 = 10940;
    const TRADE_BRACERS: u32 = 5000;

    /// An enchanter with two Strange Dust and the enchant learned, a customer holding bracers, and
    /// an open trade in which the customer has put the bracers in the will-not-be-traded slot.
    fn arrange_trade_enchant() -> (
        crate::world::harness::TestMap,
        shared::ObjectGuid,
        shared::ObjectGuid,
        shared::ObjectGuid,
    ) {
        arrange_trade_enchant_costing(0)
    }

    /// [`arrange_trade_enchant`] with an enchant that lists `mana_cost` mana.
    fn arrange_trade_enchant_costing(
        mana_cost: u32,
    ) -> (
        crate::world::harness::TestMap,
        shared::ObjectGuid,
        shared::ObjectGuid,
        shared::ObjectGuid,
    ) {
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = TRADE_ENCHANT_SPELL;
        spell.mana_cost = mana_cost;
        spell.effect[0] = 53;
        spell.misc_value[0] = i32::try_from(TRADE_ENCHANT_ID).expect("small enchant id");
        spell.reagents[0] = (TRADE_DUST, 1);
        let mut fixture = crate::world::harness::TestMap::new()
            .with_spells([spell])
            .with_dbc(|dbc| dbc.push_spell_item_enchantment(TRADE_ENCHANT_ID, 0));
        let enchanter = fixture.spawn_player(|player| {
            player.spells.push(TRADE_ENCHANT_SPELL);
            player
                .items
                .push(backpack_item(TRADE_DUST, BACKPACK_START, TRADE_DUST, 2));
        });
        let bracers = backpack_item(TRADE_BRACERS, BACKPACK_START, TRADE_BRACERS, 1);
        let bracers_guid = bracers.guid;
        let customer = fixture.spawn_player(|player| player.items.push(bracers));
        let trades = &mut fixture.map().sim.interactions.trades;
        trades.insert(enchanter, crate::trade::TradeData::new(customer));
        let mut offer = crate::trade::TradeData::new(enchanter);
        *offer
            .items
            .get_mut(usize::from(crate::trade::TRADE_SLOT_NONTRADED))
            .expect("the window has a will-not-be-traded slot") = Some(bracers_guid);
        trades.insert(customer, offer);
        let _ = fixture.drain_packets(enchanter);
        (fixture, enchanter, customer, bracers_guid)
    }

    /// How many of `entry` `owner` holds.
    fn held(
        fixture: &mut crate::world::harness::TestMap,
        owner: shared::ObjectGuid,
        entry: u32,
    ) -> u32 {
        match fixture.map().sim.map.get(owner) {
            Some(crate::entities::Entity::Player(player)) => player.count_item(entry),
            _ => 0,
        }
    }

    /// The permanent enchant on `owner`'s `item`.
    fn perm_enchant(
        fixture: &mut crate::world::harness::TestMap,
        owner: shared::ObjectGuid,
        item: shared::ObjectGuid,
    ) -> u32 {
        match fixture.map().sim.map.get(owner) {
            Some(crate::entities::Entity::Player(player)) => player
                .items
                .iter()
                .find(|owned| owned.guid == item)
                .map_or(0, |owned| owned.perm_enchant),
            _ => 0,
        }
    }

    /// An enchant cast at the will-not-be-traded slot (`TARGET_FLAG_TRADE_ITEM`, whose item "guid"
    /// on the wire is the trade-slot number 6) is HELD on the enchanter's offer: nothing is cast and
    /// no reagent is spent until both sides accept. Then the spell runs, triggered with forced
    /// costs, the dust is consumed and the customer's bracers carry the enchant.
    ///
    /// The port forwarded the slot number as an inventory guid and dropped the mask, so the cast
    /// ran as an ordinary enchant on "item 6": the dust was spent, nothing was held, and the
    /// bracers were never enchanted.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::Update` (:225-230) and the
    /// `TARGET_FLAG_TRADE_ITEM` arm of `Spell::CheckCast` (:5963-5980, `SetSpell` +
    /// `SPELL_FAILED_DONT_REPORT`); classic/src/game/Trade/TradeHandler.cpp
    /// `HandleAcceptTradeOpcode` (:325-357 the `TRIGGERED_FORCE_COSTS` spell, :477 `SpellStart`)
    #[tokio::test]
    async fn an_enchant_on_the_nontraded_slot_is_held_until_the_trade_completes() {
        // Arrange
        let (mut fixture, enchanter, customer, bracers) = arrange_trade_enchant();

        // Act: CMSG_CAST_SPELL, mask TARGET_FLAG_TRADE_ITEM, packed guid 6.
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );

        // Assert: held, not cast.
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            2,
            "no reagent is spent at offer time"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&enchanter)
                .map(|t| t.spell),
            Some(TRADE_ENCHANT_SPELL),
            "the spell is held on the enchanter's offer"
        );
        assert_eq!(perm_enchant(&mut fixture, customer, bracers), 0);

        // Act: both accept.
        super::complete_trade(fixture.map(), enchanter, customer);

        // Assert: the held spell ran with its costs.
        assert_eq!(
            perm_enchant(&mut fixture, customer, bracers),
            TRADE_ENCHANT_ID,
            "the customer's bracers carry the enchant"
        );
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            1,
            "one dust is consumed at completion"
        );
    }

    /// A completed trade's held spell pays its reagents but no power: it is cast
    /// `TRIGGERED_OLD_TRIGGERED | TRIGGERED_FORCE_COSTS`, and `CheckCast` prices a spell
    /// (`CheckPower` sets `m_powerCost`) only when it is not triggered, forced costs or not.
    ///
    /// The port priced it with the enchanter's `power_cost` and took the mana.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151-5153),
    /// `Spell::TakePower` (:4399); classic/src/game/Trade/TradeHandler.cpp
    /// `HandleAcceptTradeOpcode` (:340)
    #[tokio::test]
    async fn a_traded_enchant_takes_its_reagent_but_no_mana() {
        // Arrange: the enchant lists a 100-mana cost; the enchanter holds 1000 of 1000.
        let (mut fixture, enchanter, customer, bracers) = arrange_trade_enchant_costing(100);
        if let Some(crate::entities::Entity::Player(player)) =
            fixture.map().sim.map.get_mut(enchanter)
        {
            // A mage, so the pool is mana.
            player.class = 8;
            player.power = 1000;
            player.max_power = 1000;
        }
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );

        // Act
        super::complete_trade(fixture.map(), enchanter, customer);

        // Assert
        assert_eq!(
            perm_enchant(&mut fixture, customer, bracers),
            TRADE_ENCHANT_ID
        );
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            1,
            "the dust is paid"
        );
        let mana = match fixture.map().sim.map.get(enchanter) {
            Some(crate::entities::Entity::Player(player)) => player.power,
            _ => 0,
        };
        assert_eq!(mana, 1000, "a triggered trade cast takes no mana");
    }

    /// When the customer takes the item out of the will-not-be-traded slot, the enchanter's held
    /// spell is dropped the way `SetSpell(0)` drops it: the enchanter's own window is refreshed
    /// (`Update(false)`, the "their window" byte clear) and the customer is sent the enchanter's
    /// offer again (`Update(true)`), both now carrying spell 0.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `TradeData::SetItem` (:399-404 —
    /// `GetTraderData()->SetSpell(0)`) → `TradeData::SetSpell` (:407-422)
    #[tokio::test]
    async fn clearing_the_nontraded_slot_drops_the_partners_held_spell_in_both_windows() {
        // Arrange: the enchant is held on the enchanter's offer.
        let (mut fixture, enchanter, customer, _) = arrange_trade_enchant();
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );
        let _ = fixture.drain_packets(enchanter);
        let _ = fixture.drain_packets(customer);

        // Act
        super::clear_trade_item(fixture.map(), customer, crate::trade::TRADE_SLOT_NONTRADED);

        // Assert
        let extended = |packets: Vec<crate::world::Outgoing>| -> Vec<(u8, u32)> {
            packets
                .into_iter()
                .filter_map(|out| match out {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == wire::SMSG_TRADE_STATUS_EXTENDED =>
                    {
                        let spell = body
                            .get(13..17)
                            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                            .map(u32::from_le_bytes)?;
                        Some((*body.first()?, spell))
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&enchanter)
                .map(|t| t.spell),
            Some(0)
        );
        assert!(
            extended(fixture.drain_packets(enchanter)).contains(&(0, 0)),
            "the enchanter's own window shows the spell gone"
        );
        assert!(
            extended(fixture.drain_packets(customer)).contains(&(1, 0)),
            "the customer is sent the enchanter's offer without it"
        );
    }

    /// A held spell is re-checked when both sides accept: with its reagents gone from the bags the
    /// trade does not go through, the spell is dropped, and nothing is enchanted.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp `HandleAcceptTradeOpcode` (:345-356 —
    /// `CheckCast(true)` fails → `SendCastResult`, `SetSpell(0)`, return)
    #[tokio::test]
    async fn a_held_spell_whose_reagents_are_gone_stops_the_trade() {
        // Arrange: the enchant is held, then the dust leaves the enchanter's bags.
        let (mut fixture, enchanter, customer, bracers) = arrange_trade_enchant();
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );
        if let Some(crate::entities::Entity::Player(player)) =
            fixture.map().sim.map.get_mut(enchanter)
        {
            player.items.retain(|item| item.entry != TRADE_DUST);
        }

        // Act
        super::complete_trade(fixture.map(), enchanter, customer);

        // Assert
        assert!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .contains_key(&enchanter),
            "the trade is still open"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&enchanter)
                .map(|t| t.spell),
            Some(0),
            "the held spell is dropped"
        );
        assert_eq!(perm_enchant(&mut fixture, customer, bracers), 0);
    }

    /// The accept-time re-check counts reagents the way every `CheckItems` does, outside the bank:
    /// with the enchanter's dust banked away the held spell is refused and the trade stops, just as
    /// it does with the dust gone.
    ///
    /// The port's re-check counted the bank too, so the trade went through on banked dust.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp `HandleAcceptTradeOpcode` (:345) →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6588, `HasItemCount(itemid,
    /// itemcount)`, whose `inBankAlso` defaults to `false`)
    #[tokio::test]
    async fn a_held_spell_whose_reagents_are_banked_stops_the_trade() {
        // Arrange: the enchant is held, then the dust moves into a core bank slot.
        let (mut fixture, enchanter, customer, bracers) = arrange_trade_enchant();
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );
        if let Some(crate::entities::Entity::Player(player)) =
            fixture.map().sim.map.get_mut(enchanter)
        {
            for item in player
                .items
                .iter_mut()
                .filter(|item| item.entry == TRADE_DUST)
            {
                item.bag = crate::inventory::BUILTIN_BAG;
                item.slot = crate::inventory::BANK_ITEM_START;
            }
        }

        // Act
        super::complete_trade(fixture.map(), enchanter, customer);

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&enchanter)
                .map(|t| t.spell),
            Some(0),
            "the held spell is dropped"
        );
        assert_eq!(perm_enchant(&mut fixture, customer, bracers), 0);
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            2,
            "the banked dust is untouched"
        );
    }

    /// Sharpen Blade's shape: an item's on-use `SPELL_EFFECT_ENCHANT_ITEM_TEMPORARY` (54) laying
    /// [`STONE_ENCHANT_ID`], used from [`STONE`] (one expendable charge).
    const STONE: u32 = 2862;
    const STONE_SPELL: u32 = 2828;
    const STONE_ENCHANT_ID: u32 = 40;
    const BLADE: u32 = 2488;

    /// A player carrying a sharpening stone and a blade, and a customer whose own blade sits in
    /// the will-not-be-traded slot of an open trade with them. Returns `(map, user, customer,
    /// own_blade, customer_blade)`.
    fn arrange_stone_use() -> (
        crate::world::harness::TestMap,
        shared::ObjectGuid,
        shared::ObjectGuid,
        shared::ObjectGuid,
        shared::ObjectGuid,
    ) {
        use crate::items::{ItemUse, ItemUseSpell, ItemUseStore};
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = STONE_SPELL;
        spell.effect[0] = 54;
        spell.misc_value[0] = i32::try_from(STONE_ENCHANT_ID).expect("small enchant id");
        let mut fixture = crate::world::harness::TestMap::new()
            .with_spells([spell])
            .with_dbc(|dbc| dbc.push_spell_item_enchantment(STONE_ENCHANT_ID, 0));
        fixture.map().sim.item_store = std::sync::Arc::new(ItemUseStore::from_rows(
            [(
                STONE,
                ItemUse {
                    spells: vec![ItemUseSpell {
                        index: 0,
                        spell: STONE_SPELL,
                        charges: -1,
                        cooldown_ms: -1,
                        category: 0,
                        category_cooldown_ms: -1,
                        no_delay: false,
                    }],
                    equip_spells: Vec::new(),
                    combat_spells: Vec::new(),
                },
            )],
            [],
        ));
        let own_blade = backpack_item(BLADE, BACKPACK_START + 1, BLADE, 1);
        let own_blade_guid = own_blade.guid;
        let user = fixture.spawn_player(move |player| {
            let mut stone = backpack_item(STONE, BACKPACK_START, STONE, 1);
            stone.spell_charges = -1;
            player.items.push(stone);
            player.items.push(own_blade);
        });
        let customer_blade = backpack_item(BLADE + 1, BACKPACK_START, BLADE, 1);
        let customer_blade_guid = customer_blade.guid;
        let customer = fixture.spawn_player(|player| player.items.push(customer_blade));
        let trades = &mut fixture.map().sim.interactions.trades;
        trades.insert(user, crate::trade::TradeData::new(customer));
        let mut offer = crate::trade::TradeData::new(user);
        *offer
            .items
            .get_mut(usize::from(crate::trade::TRADE_SLOT_NONTRADED))
            .expect("the window has a will-not-be-traded slot") = Some(customer_blade_guid);
        trades.insert(customer, offer);
        let _ = fixture.drain_packets(user);
        (fixture, user, customer, own_blade_guid, customer_blade_guid)
    }

    /// The temporary enchant on `owner`'s `item`.
    fn temp_enchant(
        fixture: &mut crate::world::harness::TestMap,
        owner: shared::ObjectGuid,
        item: shared::ObjectGuid,
    ) -> u32 {
        match fixture.map().sim.map.get(owner) {
            Some(crate::entities::Entity::Player(player)) => player
                .items
                .iter()
                .find(|owned| owned.guid == item)
                .and_then(|owned| owned.temp_enchant)
                .map_or(0, |enchant| enchant.id),
            _ => 0,
        }
    }

    /// `CMSG_USE_ITEM` carries a whole `SpellCastTargets` block: a sharpening stone used on the
    /// player's own blade sharpens THAT blade (the item target used to be dropped, so the on-use
    /// spell had nothing to enchant).
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleUseItemOpcode` (`recvPacket >>
    /// targets`, `targets.Update(pUser)`) → `Player::CastItemUseSpell`
    #[tokio::test]
    async fn a_sharpening_stone_used_on_an_own_blade_sharpens_it() {
        let (mut fixture, user, _, own_blade, _) = arrange_stone_use();

        fixture.map().use_item_with_targets(
            user,
            crate::inventory::BUILTIN_BAG,
            BACKPACK_START,
            0,
            None,
            Some(own_blade),
            false,
        );

        assert_eq!(
            temp_enchant(&mut fixture, user, own_blade),
            STONE_ENCHANT_ID,
            "the targeted blade carries the stone's enchant"
        );
        assert_eq!(held(&mut fixture, user, STONE), 0, "the stone is used up");
    }

    /// A sharpening stone used on the will-not-be-traded slot (`TARGET_FLAG_TRADE_ITEM`, item field
    /// = slot 6) is held on the trade WITH its stone, and at completion sharpens the customer's
    /// blade and spends the stone.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5963-5980,
    /// `my_trade->SetSpell(m_spellInfo->Id, m_CastItem)`); classic/src/game/Trade/TradeHandler.cpp
    /// `HandleAcceptTradeOpcode` (:324-340, `my_spell->SetCastItem(castItem)`)
    #[tokio::test]
    async fn a_sharpening_stone_used_on_the_nontraded_slot_is_held_with_its_stone() {
        let (mut fixture, user, customer, _, customer_blade) = arrange_stone_use();

        fixture.map().use_item_with_targets(
            user,
            crate::inventory::BUILTIN_BAG,
            BACKPACK_START,
            0,
            None,
            Some(shared::ObjectGuid::from_raw(u64::from(
                crate::trade::TRADE_SLOT_NONTRADED,
            ))),
            true,
        );

        let offer = fixture
            .map()
            .sim
            .interactions
            .trades
            .get(&user)
            .map(|trade| (trade.spell, trade.spell_cast_item.is_some()));
        assert_eq!(
            offer,
            Some((STONE_SPELL, true)),
            "the stone's spell is held together with the stone"
        );
        assert_eq!(held(&mut fixture, user, STONE), 1, "nothing is spent yet");
        assert_eq!(temp_enchant(&mut fixture, customer, customer_blade), 0);

        super::complete_trade(fixture.map(), user, customer);

        assert_eq!(
            temp_enchant(&mut fixture, customer, customer_blade),
            STONE_ENCHANT_ID,
            "the customer's blade is sharpened at completion"
        );
        assert_eq!(held(&mut fixture, user, STONE), 0, "the stone is spent");
    }

    /// `CheckItems`' enchant arms run for an enchant on the caster's OWN item too, not only for the
    /// trade slot: with no item target the cast is `SPELL_FAILED_ITEM_GONE`, and an item below the
    /// enchant's base level is `SPELL_FAILED_LOWLEVEL` — neither spends the dust.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6665-6672 — `if
    /// (!targetItem) return SPELL_FAILED_ITEM_GONE; if (ItemLevel < baseLevel) return
    /// SPELL_FAILED_LOWLEVEL;`, and :6688-6691 for the temporary enchant)
    #[tokio::test]
    async fn an_own_item_enchant_without_a_target_or_on_a_low_item_is_refused() {
        use crate::spells::CastFailure;
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = TRADE_ENCHANT_SPELL;
        spell.effect[0] = 53;
        spell.misc_value[0] = i32::try_from(TRADE_ENCHANT_ID).expect("small enchant id");
        spell.reagents[0] = (TRADE_DUST, 1);
        spell.base_level = 20;
        let mut fixture = crate::world::harness::TestMap::new()
            .with_named_items([(TRADE_BRACERS, "Bracers")])
            .with_spells([spell])
            .with_dbc(|dbc| dbc.push_spell_item_enchantment(TRADE_ENCHANT_ID, 0));
        let bracers = backpack_item(TRADE_BRACERS, BACKPACK_START + 1, TRADE_BRACERS, 1);
        let bracers_guid = bracers.guid;
        let enchanter = fixture.spawn_player(move |player| {
            player.spells.push(TRADE_ENCHANT_SPELL);
            player
                .items
                .push(backpack_item(TRADE_DUST, BACKPACK_START, TRADE_DUST, 2));
            player.items.push(bracers);
        });
        let cast_results = |fixture: &mut crate::world::harness::TestMap| -> Vec<Vec<u8>> {
            fixture
                .drain_packets(enchanter)
                .into_iter()
                .filter_map(|out| match out {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == crate::update::SMSG_CAST_RESULT =>
                    {
                        Some(body)
                    }
                    _ => None,
                })
                .collect()
        };
        let _ = fixture.drain_packets(enchanter);

        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: None,
                trade_item: false,
                ..crate::world::ClientCastTargets::default()
            },
        );
        assert_eq!(
            cast_results(&mut fixture),
            vec![
                crate::update::cast_result_fail(TRADE_ENCHANT_SPELL, CastFailure::ITEM_GONE, &[]).1
            ],
            "no item target: SPELL_FAILED_ITEM_GONE"
        );

        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(bracers_guid),
                trade_item: false,
                ..crate::world::ClientCastTargets::default()
            },
        );
        assert_eq!(
            cast_results(&mut fixture),
            vec![
                crate::update::cast_result_fail(TRADE_ENCHANT_SPELL, CastFailure::LOWLEVEL, &[]).1
            ],
            "an item-level-1 item under a level-20 enchant: SPELL_FAILED_LOWLEVEL"
        );
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            2,
            "no dust is spent"
        );
        assert_eq!(perm_enchant(&mut fixture, enchanter, bracers_guid), 0);
    }

    /// A held item spell whose item has left the bags is dropped silently at accept, and the trade
    /// does not go through.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp `HandleAcceptTradeOpcode` (:329-336 —
    /// `my_trade->HasSpellCastItem() && !castItem` → `SetSpell(0)`, return)
    #[tokio::test]
    async fn a_held_stone_spell_whose_stone_is_gone_stops_the_trade() {
        let (mut fixture, user, customer, _, customer_blade) = arrange_stone_use();
        fixture.map().use_item_with_targets(
            user,
            crate::inventory::BUILTIN_BAG,
            BACKPACK_START,
            0,
            None,
            Some(shared::ObjectGuid::from_raw(u64::from(
                crate::trade::TRADE_SLOT_NONTRADED,
            ))),
            true,
        );
        if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(user) {
            player.items.retain(|item| item.entry != STONE);
        }

        super::complete_trade(fixture.map(), user, customer);

        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&user)
                .map(|trade| (trade.spell, trade.spell_cast_item)),
            Some((0, None)),
            "the trade stays open and the held spell is dropped"
        );
        assert_eq!(temp_enchant(&mut fixture, customer, customer_blade), 0);
    }

    /// A trade-slot cast aimed at any slot other than will-not-be-traded is refused with
    /// `SPELL_FAILED_ITEM_NOT_READY`, and outside a trade with `SPELL_FAILED_NOT_TRADING`; neither
    /// costs anything nor holds a spell.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5963-5980)
    #[tokio::test]
    async fn a_trade_slot_cast_off_the_nontraded_slot_or_outside_a_trade_is_refused() {
        // Arrange
        let (mut fixture, enchanter, customer, _) = arrange_trade_enchant();

        // Act: slot 0, a traded slot.
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(0)),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );

        // Assert
        assert_eq!(held(&mut fixture, enchanter, TRADE_DUST), 2);
        assert_eq!(
            fixture
                .map()
                .sim
                .interactions
                .trades
                .get(&enchanter)
                .map(|t| t.spell),
            Some(0)
        );
        let refused = fixture.sent_opcodes(enchanter);
        assert!(
            refused.contains(&wire::SMSG_CAST_RESULT),
            "the refusal is reported"
        );

        // Act: the trade is gone.
        fixture.map().sim.interactions.trades.remove(&enchanter);
        fixture.map().sim.interactions.trades.remove(&customer);
        crate::world::cast_state::client_cast(
            fixture.map(),
            enchanter,
            TRADE_ENCHANT_SPELL,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(shared::ObjectGuid::from_raw(u64::from(
                    crate::trade::TRADE_SLOT_NONTRADED,
                ))),
                trade_item: true,
                ..crate::world::ClientCastTargets::default()
            },
        );

        // Assert
        assert_eq!(
            held(&mut fixture, enchanter, TRADE_DUST),
            2,
            "NOT_TRADING costs nothing"
        );
    }

    /// An expendable item's charge count reaches the trade window as a RAW reinterpret of the
    /// signed field, exactly as it reaches the client in the item's own update block.
    ///
    /// A 1.12 charged consumable stores its remaining uses NEGATIVE when the item is destroyed on
    /// the last use (`item_template.spellcharges_1 < 0` on 2909 of the 2932 charged templates —
    /// 2210 of them freely tradeable). The port clamped with `.max(0)`, so every one of those
    /// offered `0` and the partner's window read them as spent.
    ///
    /// Mutation: `.max(0).unsigned_abs()`, `.unsigned_abs()`, or `.clamp(0, i32::MAX)` on the
    /// charge count fails this test and only this test.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::SendUpdateTrade` (:96
    /// `data << uint32(item->GetSpellCharges())`); the same cast in
    /// `AuctionHouseMgr.cpp:722` carries the comment `// item->charge FFFFFFF`.
    #[tokio::test]
    async fn a_part_spent_expendable_offers_its_negative_charge_count_unclamped() {
        // Arrange: a player holding a 20-use expendable with 3 uses left.
        let mut fixture = crate::world::harness::TestMap::new();
        let mut spent = OwnedItem::test_dummy(4242);
        spent.spell_charges = -3;
        let item_guid = spent.guid;
        let owner = fixture.spawn_player(|player| player.items.push(spent));

        // Act
        let info = super::trade_slot_info(fixture.map(), owner, item_guid)
            .expect("the owner's placed item resolves");

        // Assert: -3 as the client reads it, not 0 and not 3.
        assert_eq!(info.spell_charges, 0xFFFF_FFFD);
    }

    /// A positively-charged item (a 5-charge trinket that survives) is unaffected by the cast.
    ///
    /// upstream: the same `uint32(GetSpellCharges())` — a positive count reinterprets to itself.
    #[tokio::test]
    async fn a_positively_charged_item_offers_its_count_verbatim() {
        // Arrange
        let mut fixture = crate::world::harness::TestMap::new();
        let mut charged = OwnedItem::test_dummy(4243);
        charged.spell_charges = 5;
        let item_guid = charged.guid;
        let owner = fixture.spawn_player(|player| player.items.push(charged));

        // Act
        let info = super::trade_slot_info(fixture.map(), owner, item_guid)
            .expect("the owner's placed item resolves");

        // Assert
        assert_eq!(info.spell_charges, 5);
    }
}
