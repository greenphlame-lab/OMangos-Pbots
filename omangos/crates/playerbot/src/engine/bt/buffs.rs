//! Group-buff behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! Buff-application leaves: keep the party's group buffs up (`tick_buff` + `find_buff_target`) and the
//! mana-conservation gate that suppresses low-value self-buffs. `find_buff_target` is shared with the
//! combat rotations. Byte-identical: the items move verbatim from `bt.rs`.

use crate::bot::settings::StrategyFlags;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::noncombat::buffing::GroupBuff;
use playerbot_world::{UnitHandle, World};

/// upstream `AiPlayerbot.MediumMana` (`PlayerbotAIConfig.cpp:155`, default 40%) — the mana fraction
/// below which a bot is "low enough" to conserve. Hardcoded like the other BT thresholds (e.g.
/// `MANA_DRINK_THRESHOLD`) until `BotAiConfig` is plumbed through `TickContext`.
const CONSERVE_MANA_MEDIUM_MANA: f32 = 0.40;
/// upstream `AiPlayerbot.LowHealth` (`PlayerbotAIConfig.cpp:151`, default 50%) — at or below this
/// health the bot is in an emergency and never conserves (it casts whatever keeps it alive).
const CONSERVE_MANA_LOW_HEALTH: f32 = 0.50;

/// upstream `ConserveManaMultiplier` (`strategy/generic/ConserveManaStrategy.cpp`). Gated behind the
/// `conserve mana` strategy (`StrategyFlags::CONSERVE_MANA`), which `AiFactory.cpp:648` removes by
/// default for random bots. The multiplier zeroes the relevance of a `CastBuffSpellAction` (which
/// targets `"self target"` = the bot) when, in order:
///   * health ≥ `lowHealth` (in a health emergency it returns 1.0 — no suppression),
///   * `action->GetTarget() == "current target"` — a self-buff's target is the bot, so this holds
///     only when the bot's current target *is itself* (faithfully reproduced; in practice the bot
///     rarely selects itself, so like upstream this gate seldom fires),
///   * the bot is a mana user at medium mana (`hasMana && mana% < mediumMana`).
///
/// The per-spell `powerType == POWER_MANA` guard is implicit here: self-buffs cast by a mana user
/// are mana spells. Returns `true` when a self-buff should be suppressed this tick.
fn conserve_mana_suppresses_self_buff<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    let enabled = ctx
        .settings
        .strategies
        .has_any(StrategyFlags::CONSERVE_MANA);
    if !enabled {
        return false;
    }
    // Only mana users conserve (upstream `hasMana`); `unit_power_type == 0` is `POWER_MANA`.
    if ctx.self_power_type() != 0 {
        return false;
    }
    // No suppression while low on health (upstream `health < lowHealth → 1.0`).
    if ctx.self_hp_pct() < CONSERVE_MANA_LOW_HEALTH {
        return false;
    }
    // upstream `action->GetTarget() != current target → 1.0`: a self-buff only matches when the bot
    // is targeting itself.
    if ctx.current_target() != Some(ctx.bot_handle) {
        return false;
    }
    // Suppress only at medium mana (upstream `mana < mediumMana`).
    ctx.self_mana_pct() < CONSERVE_MANA_MEDIUM_MANA
}

pub(crate) fn tick_buff<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    buffs: &[GroupBuff],
) -> BtResult {
    for buff in buffs {
        if let Some(target_handle) = find_buff_target(ctx, buff) {
            // Claim the buff target via group state so other bots with the
            // same buff skip this target. TTL 10s covers cast + GCD.
            if let Some(gh) = ctx.group_handle {
                let claim =
                    crate::engine::claim::ClaimData::BuffTarget(target_handle, buff.spell_id.raw());
                if let Some(mut gs) = gh.state().try_write()
                    && !gs.encounter.claims.try_claim(
                        ctx.bot_handle,
                        claim,
                        10_000,
                        ctx.server_time_ms,
                    )
                {
                    // Another bot already claimed this buff target — skip.
                    continue;
                }
            }
            if ctx.interface.cast_spell(buff.spell_id, target_handle) {
                ctx.note_spell_cast(buff.spell_id);
                return BtResult::Success;
            }
        }
    }
    BtResult::Failure
}

pub(crate) fn find_buff_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    buff: &GroupBuff,
) -> Option<u64> {
    use crate::engine::aura_helpers::has_any_rank;
    use crate::noncombat::buffing::BuffTarget;

    let me = ctx.bot_handle;
    match buff.target {
        BuffTarget::Me => {
            // A self-buff is a `CastBuffSpellAction` upstream — suppressed by `ConserveManaMultiplier`
            // when the `conserve mana` strategy is active and the bot is conserving (see helper).
            if conserve_mana_suppresses_self_buff(ctx)
                || has_any_rank(ctx.interface, me, buff.aura_ranks)
            {
                None
            } else {
                Some(me)
            }
        }
        BuffTarget::Tank => ctx
            .group_tank()
            .filter(|&t| !has_any_rank(ctx.interface, t, buff.aura_ranks)),
        BuffTarget::Healer => ctx
            .interface
            .group_get_healer()
            .filter(|&h| !has_any_rank(ctx.interface, h, buff.aura_ranks)),
        BuffTarget::AnyMember => {
            // A unit needs the buff when it lacks every rank and — for an Intellect/Spirit buff —
            // is a mana user (upstream's MANGOSBOT_ZERO predicate skips mana buffs on Rage/Energy/
            // Focus units; `unit_power_type == 0` is `POWER_MANA`).
            let needs = |iface: &W, h: UnitHandle| {
                !has_any_rank(iface, h, buff.aura_ranks)
                    && (!buff.mana_only || iface.unit_power_type(h) == 0)
            };
            // Self first. Note: unlike heal, party-buffs do NOT consider the bot's OWN pet —
            // upstream's `FindPartyMember` roster excludes the bot, so a bot only buffs *other*
            // members' pets (a grouped hunter/warlock pet), which it reaches below.
            if needs(ctx.interface, me) {
                return Some(me);
            }
            for h in ctx.group_members().iter().copied() {
                if h == 0 || h == me {
                    continue;
                }
                if needs(ctx.interface, h) {
                    return Some(h);
                }
                // The member's active combat pet is a buff target too — upstream `FindPartyMember`
                // checks `player->GetPet()` for the same missing-aura predicate.
                let pet = ctx.interface.unit_pet_handle(h);
                if pet != 0 && ctx.interface.unit_is_alive(pet) && needs(ctx.interface, pet) {
                    return Some(pet);
                }
            }
            None
        }
    }
}
