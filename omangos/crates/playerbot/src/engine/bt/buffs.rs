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
    /// Max distance (yards) at which an out-of-combat rezzer holds buffs to rez a dead ally first.
    /// Kept tight (45 yd, just outside 30 yd rez range) so a distant corpse never stalls party buffs.
    const REZ_PRIORITY_RANGE: f32 = 45.0;
    /// Same freshness window as `Bt::Recovering` (`interpreter.rs`) so buffing never stands a
    /// drinking/eating bot up mid-drink.
    const RECOVERING_FRESH_MS: u64 = 5_000;

    // Never cast a buff while already casting/channeling, while on GCD (including a cast just
    // queued by `Tree::World` on this same tick, such as `Resurrection` or a heal), or while
    // actively drinking/eating.
    if ctx.self_is_casting()
        || ctx.self_is_channeling()
        || ctx.gcd_active()
        || ctx
            .blackboard
            .get_u64(crate::engine::blackboard::Key::RecoverActiveMs)
            .is_some_and(|stamp| ctx.server_time_ms.saturating_sub(stamp) < RECOVERING_FRESH_MS)
    {
        return BtResult::Failure;
    }

    // Out-of-combat rezzers (Priest/Paladin/Shaman) never burn mana or GCD on party buffs while a
    // nearby group member is lying dead on this map: let them drink up and resurrect first, then
    // buff everyone (including the freshly rezzed ally).
    if !ctx.in_combat()
        && matches!(
            ctx.class,
            crate::bot::state::PlayerClass::Priest
                | crate::bot::state::PlayerClass::Paladin
                | crate::bot::state::PlayerClass::Shaman
        )
        && ctx
            .interface
            .find_dead_party_member()
            .is_some_and(|dead| ctx.interface.unit_distance(dead) < REZ_PRIORITY_RANGE)
    {
        return BtResult::Failure;
    }

    for buff in buffs {
        // The buff lists name each spell's top rank; a leveling bot casts the highest rank it has
        // learned. Asking for an unlearned rank is refused by the spellbook check, which used to
        // leave every bot below its class's top buff rank buffing nobody at all.
        // upstream: casting by name → `Player::HasSpell` picks the highest learned rank.
        let spell = ctx.interface.highest_known_rank(buff.spell_id);
        // A refused cast on one member (out of range, out of sight) moves on to the next one who
        // still needs the buff instead of giving up on the whole party for this poll.
        let mut tried: Vec<u64> = Vec::new();
        while tried.len() < MAX_BUFF_TARGET_TRIES {
            let Some(target_handle) = find_buff_target_excluding(ctx, buff, &tried) else {
                break;
            };
            tried.push(target_handle);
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
            if ctx.interface.cast_spell(spell, target_handle) {
                ctx.note_spell_cast(spell);
                return BtResult::Success;
            }
        }
    }
    BtResult::Failure
}

/// The group's tanks, for a buff meant for them (Thorns on the tank): the designated main tank when
/// the group has one; otherwise every other member who tanks (a warrior or paladin, a druid in bear
/// form), and the bot itself only when its own role is tank.
///
/// This used `group_tank`, whose fallback walks the bot first and takes the first tank-CAPABLE
/// class, so a druid always picked itself, saw its own Thorns, and never buffed the warrior it was
/// grouped with. upstream: `BuffOnTankTrigger` → `PartyMemberWithoutAuraValue` filtered on
/// `PlayerbotAI::IsTank` (a bot's tank strategy; a player's class, bear form for a druid).
fn group_tanks<W: World + 'static>(ctx: &TickContext<'_, W>) -> Vec<UnitHandle> {
    /// `CLASS_WARRIOR`, `CLASS_PALADIN`, `CLASS_DRUID`.
    const WARRIOR: u8 = 1;
    const PALADIN: u8 = 2;
    const DRUID: u8 = 11;
    /// `FORM_BEAR`, `FORM_DIREBEAR`.
    const BEAR_FORMS: [u8; 2] = [5, 8];
    if let Some(gs) = ctx.group_state
        && let Some(main_tank) = gs.coordination.main_tank()
    {
        return vec![main_tank];
    }
    let me = ctx.bot_handle;
    let mut tanks: Vec<UnitHandle> = ctx
        .group_members()
        .iter()
        .copied()
        .filter(|&h| h != 0 && h != me)
        .filter(|&h| match ctx.interface.unit_class(h) {
            WARRIOR | PALADIN => true,
            DRUID => BEAR_FORMS.contains(&ctx.interface.unit_shapeshift_form(h)),
            _ => false,
        })
        .collect();
    if ctx.is_tank() {
        tanks.push(me);
    }
    tanks
}

/// How many party members one buff poll offers a buff to before moving on (a full party plus pets).
const MAX_BUFF_TARGET_TRIES: usize = 10;

#[cfg(test)]
pub(crate) fn find_buff_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    buff: &GroupBuff,
) -> Option<u64> {
    find_buff_target_excluding(ctx, buff, &[])
}

/// [`find_buff_target`], passing over the units in `skip` (ones this poll already tried).
fn find_buff_target_excluding<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    buff: &GroupBuff,
    skip: &[u64],
) -> Option<u64> {
    use crate::engine::aura_helpers::has_any_rank;
    use crate::noncombat::buffing::BuffTarget;

    let me = ctx.bot_handle;
    let fresh = |h: &u64| !skip.contains(h);
    match buff.target {
        BuffTarget::Me => {
            // A self-buff is a `CastBuffSpellAction` upstream — suppressed by `ConserveManaMultiplier`
            // when the `conserve mana` strategy is active and the bot is conserving (see helper).
            if conserve_mana_suppresses_self_buff(ctx)
                || has_any_rank(ctx.interface, me, buff.aura_ranks)
            {
                None
            } else {
                Some(me).filter(fresh)
            }
        }
        BuffTarget::Tank => group_tanks(ctx).into_iter().filter(fresh).find(|&t| {
            (t == me || ctx.interface.unit_is_alive(t))
                && !has_any_rank(ctx.interface, t, buff.aura_ranks)
        }),
        BuffTarget::Healer => ctx
            .interface
            .group_get_healer()
            .filter(|&h| {
                (h == me || ctx.interface.unit_is_alive(h))
                    && !has_any_rank(ctx.interface, h, buff.aura_ranks)
            })
            .filter(fresh),
        BuffTarget::AnyMember => {
            // A unit needs the buff when it lacks every rank and — for an Intellect/Spirit buff —
            // is a mana user (upstream's MANGOSBOT_ZERO predicate skips mana buffs on Rage/Energy/
            // Focus units; `unit_power_type == 0` is `POWER_MANA`).
            let needs = |iface: &W, h: UnitHandle| {
                !skip.contains(&h)
                    && !has_any_rank(iface, h, buff.aura_ranks)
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
                if ctx.interface.unit_is_alive(h) && needs(ctx.interface, h) {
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
