//! The `rpg bank` strategy: a bot standing at a banker puts what its item usage keeps for the bank
//! (gear a few levels off, materials for later) into it, and takes back out what it now has a use
//! for, while it has bag room. Bots reach bankers on their town errands.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/RpgStrategy.cpp
//! `RpgBankStrategy::InitNonCombatTriggers` (`"rpg bank deposit"` / `"rpg bank withdraw"`),
//! triggers/RpgTriggers.cpp `RpgBankDepositTrigger` / `RpgBankWithdrawTrigger`, values/BankValues.cpp
//! `ShouldBankDepositValue` / `ShouldBankWithdrawValue`, actions/BankAction.cpp
//! `BankAction::AutoDeposit` / `AutoWithdraw`.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::{self, ItemUsage};
use playerbot_world::{ItemId, World};

/// How near a banker the bot must stand (interaction reach).
const BANKER_REACH: f32 = 5.0;
/// Bags fuller than this (percent) take nothing out. upstream: `"bag space" > 80`.
const FULL_BAGS_PCT: u8 = 80;

/// The `rpg_bank` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rpg_bank",
        // Just above `post_auctions` (64): bank what is for later before anything is listed or sold.
        placements: &[(Tree::Maintenance, 67)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "rpg_bank",
                handler: tick_rpg_bank,
                display_text: None,
            }))
            .when(Bt::StrategyEnabled(StrategyFlags::RPG_BANK))
            .when(Bt::InCombat.not())
            .every(10_000)
        },
    }
}

/// At a friendly banker: deposit the bag items for the bank, then (with bag room) withdraw the
/// bank items no longer for it. `Success` when anything moved.
fn tick_rpg_bank<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx
        .interface
        .get_nearby_npcs(BANKER_REACH, crate::npc_flags::BANKER)
        .is_empty()
    {
        return BtResult::Failure;
    }
    let mut moved = false;
    let to_bank: Vec<u32> = ctx
        .interface
        .bot_get_inventory()
        .iter()
        .map(|item| item.item_id)
        .collect();
    let mut seen = std::collections::HashSet::new();
    for item in to_bank {
        if seen.insert(item)
            && item_usage::query_item_usage(ctx, item) == ItemUsage::Bank
            && ctx.interface.bank_deposit_item(ItemId(item))
        {
            moved = true;
        }
    }
    if ctx.interface.bot_bag_space_pct() <= FULL_BAGS_PCT {
        let banked: Vec<u32> = ctx
            .interface
            .bot_get_bank_items()
            .iter()
            .map(|item| item.item_id)
            .collect();
        let mut seen = std::collections::HashSet::new();
        for item in banked {
            if seen.insert(item)
                && item_usage::query_item_usage(ctx, item) != ItemUsage::Bank
                && ctx.interface.bank_withdraw_item(ItemId(item))
            {
                moved = true;
            }
        }
    }
    if moved {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}
