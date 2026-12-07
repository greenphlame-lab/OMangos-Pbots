//! Self-sustain behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! Out-of-combat and low-resource upkeep leaves: eat/drink consumables, conjure + use a mana gem,
//! create + apply a soulstone, and cannibalize a corpse. Byte-identical: the items move verbatim
//! from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

use super::mage_conjure_spell;

const HP_EAT_THRESHOLD: f32 = 0.70;
const HP_FULL_THRESHOLD: f32 = 0.95;
// Drink at <65% mana, matching upstream `UseFoodStrategy` (`LowMana` 65). The old 40% let a caster
// re-pull more than half empty, run dry mid-fight, and lose a winnable grind — and it sat below the
// `RecoverResources` desire's own <50% trigger, so the node no-op'd in the 40–50% band the bot
// "wanted" to drink in. upstream: `UseFoodStrategy` `LowMana` threshold.
const MANA_DRINK_THRESHOLD: f32 = 0.65;
// Drink to (near) full before getting up — stopping at 80% left the bot
// perpetually low and looking like it "didn't finish" its drink.
const MANA_FULL_THRESHOLD: f32 = 0.95;
// A bot-led run stands on whoever still sits, so its members get up with mana for the next pull
// rather than a full bar: `lead.rs` waits on a healer below `pull_min_healer_mana_pct` (70). Live
// (R13 run12): a paladin at 90% held the whole run two more minutes short of 95%. Upstream has no
// such target at all: `DrinkAction` sits out its "drink duration", and only a low-mana trigger sits
// the bot down again.
// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/UseItemAction.h `DrinkAction`
const MANA_READY_LED: f32 = 0.80;

/// Food category constants matching `WoW`'s `SpellCategory` field on
/// consumable item spells.
const FOOD_CATEGORY_FOOD: u32 = 11;
const FOOD_CATEGORY_DRINK: u32 = 59;
/// How far (yards) from where it stands a wild solo bot looks for a spot out of every mob's reach
/// to eat and drink in.
const WILD_EAT_CLEAR_RADIUS: f32 = 40.0;

/// The mana a bot drinks up to: the led-run target while it follows a bot leader, a full bar alone.
fn mana_target<W: World + 'static>(ctx: &TickContext<'_, W>) -> f32 {
    if ctx.settings.coordinator.follow_leader.is_some() {
        MANA_READY_LED
    } else {
        MANA_FULL_THRESHOLD
    }
}

/// Whether the bot sits at a meal it is still holding: it sat down to eat or drink and the eat/drink
/// leaf kept it within the last 3 s.
pub(crate) fn mid_meal<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    use crate::engine::blackboard::Key;
    ctx.blackboard.get_bool(Key::MealSeated) == Some(true)
        && ctx
            .blackboard
            .get_u64(Key::RecoverActiveMs)
            .is_some_and(|at| ctx.server_time_ms.saturating_sub(at) < 3_000)
}

/// Whether the bot held its meal within the last 2 s (`RecoverActiveMs`, refreshed each tick).
fn mid_recovery<W: World + 'static>(ctx: &TickContext<'_, W>, now: u64) -> bool {
    ctx.blackboard
        .get_u64(crate::engine::blackboard::Key::RecoverActiveMs)
        .is_some_and(|t| now.saturating_sub(t) < 2_000)
}

pub(crate) fn tick_consumables<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key as ConsumeKey, Value as ConsumeVal};
    const CONSUME_THROTTLE_MS: u64 = 24_000;
    let uses_mana = ctx.self_power_type() == 0;
    let hp_pct = ctx.self_hp_pct();
    let mana_pct = ctx.self_mana_pct();
    let now = ctx.server_time_ms;

    let hp_low = hp_pct < HP_EAT_THRESHOLD;
    let mana_low = uses_mana && mana_pct < MANA_DRINK_THRESHOLD;
    let hp_full = hp_pct >= HP_FULL_THRESHOLD;
    let mana_full = !uses_mana || mana_pct >= mana_target(ctx);

    // HYSTERESIS — this was the "gets up at ~40% mana / perpetually OOM" bug.
    // Entry threshold (start at <40% mana / <70% hp) and the FULL target (95%)
    // are DIFFERENT. The old code returned Failure the instant mana climbed back
    // over the 40% entry line, so the bot stood up still nearly empty and went
    // OOM in the very next fight. Now: once recovery starts, keep eating/drinking
    // until genuinely FULL. "Recovering" is tracked via RecoverActiveMs (refreshed
    // each tick we hold), so passing the entry line doesn't abort the recovery.
    let recovering = mid_recovery(ctx, now);

    // Never interrupt an active gather/skin cast (or final approach to a node) just to sit down and
    // eat — let `Tree::Maintenance` finish the node cleanly first, then eat on the next tick.
    if !recovering && super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }

    // Fully topped up → done. (Returning without refreshing RecoverActiveMs lets
    // the marker go stale so the watchdog/other logic see recovery has ended.)
    if hp_full && mana_full {
        return if recovering {
            meal_over(ctx)
        } else {
            BtResult::Failure
        };
    }

    // Not low enough to START, and not already mid-recovery → nothing to do.
    if !hp_low && !mana_low && !recovering {
        return BtResult::Failure;
    }

    // Can the bot ACTUALLY recover right now? A MOUNTED bot can't sit to eat, and a bot with no
    // food (nor drink, for a mana class) and no mage-conjure has nothing to consume. Without this
    // guard such a bot would `stop_moving`, mark itself "recovering" (so the anti-deadlock watchdog
    // treats the standing as intentional and never rescues it), and return `Running` forever —
    // sitting there doing nothing, even while mounted (the "stuck on eat_and_drink / sits on its
    // mount, does nothing" bug). Fail out so it falls through to grind / travel / fighting back and
    // recovers HP by natural out-of-combat regen instead. Resolve the best food/drink ONCE here and
    // reuse the handles below.
    let is_mage = ctx.class == crate::bot::state::PlayerClass::Mage;
    let food = if hp_full {
        None
    } else {
        let f = ctx.interface.find_food_drink_in_bags(FOOD_CATEGORY_FOOD);
        (f.0 != 0).then_some(f)
    };
    let drink = if uses_mana && !mana_full {
        let d = ctx.interface.find_food_drink_in_bags(FOOD_CATEGORY_DRINK);
        (d.0 != 0).then_some(d)
    } else {
        None
    };
    // A mage counts as able to eat/drink because it can conjure its own.
    let can_eat = !hp_full && (food.is_some() || is_mage);
    let can_drink = uses_mana && !mana_full && (drink.is_some() || is_mage);
    if ctx.self_is_mounted() || (!can_eat && !can_drink) {
        // Nothing to consume (or mounted) — don't freeze pretending to eat. Clear the recovery
        // marker so the watchdog sees the bot as free again, and fall through to real behaviour.
        ctx.blackboard
            .clear(crate::engine::blackboard::Key::RecoverActiveMs);
        return BtResult::Failure;
    }

    // Mark that the bot is PURPOSEFULLY recovering (about to / mid eat-drink), so
    // the anti-deadlock watchdog treats this stand as intentional. Passive idle
    // mana regen does NOT set this, so a bot merely standing while mana ticks up
    // still counts as deadlocked.
    ctx.blackboard.set(
        crate::engine::blackboard::Key::RecoverActiveMs,
        crate::engine::blackboard::Value::U64(now),
    );

    // A wild solo bot eats out of every mob's aggro reach (design D23), as `wild_rest` sits: a bot
    // that sits down to drink where it stands is found by the next patrol (the live capture: a
    // warlock drinking on the Goldshire road was jumped by a passing Defias Bandit at once).
    if super::combat_engage::wild_solo(ctx) && !ctx.self_is_channeling() {
        let me = ctx.self_pos();
        if let Some((reason, spot)) = crate::world::wild::step_clear_of_aggro(
            &*ctx.interface,
            ctx.nearby,
            me,
            me,
            WILD_EAT_CLEAR_RADIUS,
            &[],
        ) {
            let _ = ctx
                .interface
                .move_to_avoiding_mobs(spot.x, spot.y, spot.z, 0);
            let away = reason.phrase(&*ctx.interface);
            ctx.why(format_args!("stepping {away} to eat"));
            return BtResult::Running;
        }
    }

    ctx.interface.stop_moving();

    // Don't interrupt an in-progress eat/drink channel.
    if ctx.self_is_channeling() {
        return BtResult::Running;
    }

    // Already eating/drinking: do NOT re-use the item every tick. Food/drink
    // applies a sit-and-regen aura (not a channel on this core), and re-casting
    // it each tick refreshes the aura and RESETS its ~2s periodic regen tick —
    // so mana/health never actually climbs and the bot sits forever, never
    // "getting up". Use once, then let the regen run; only re-use after the
    // aura would have lapsed (throttle), or if it got interrupted.
    let last = ctx
        .blackboard
        .get_u64(ConsumeKey::LastConsumeMs)
        .unwrap_or(0);
    if now.saturating_sub(last) < CONSUME_THROTTLE_MS {
        // Mid-regen — hold and keep waiting for hp/mana to fill.
        return BtResult::Running;
    }
    ctx.blackboard
        .set(ConsumeKey::LastConsumeMs, ConsumeVal::U64(now));

    // Use the best food/drink resolved above (highest-level consumable in the requested category).
    // Gated on "not FULL" via the `food`/`drink` handles so we keep topping up to full once started.
    if !hp_full {
        if let Some(food) = food {
            sit_down_to(ctx, food);
        } else if is_mage {
            // Mage has no food — try to conjure some.
            if let Some(spell) = mage_conjure_spell(ctx, true) {
                ctx.interface.cast_spell(spell, ctx.bot_handle);
                return BtResult::Running;
            }
        }
    }
    if uses_mana && !mana_full {
        if let Some(drink) = drink {
            sit_down_to(ctx, drink);
        } else if is_mage {
            // Mage has no water — try to conjure some.
            if let Some(spell) = mage_conjure_spell(ctx, false) {
                ctx.interface.cast_spell(spell, ctx.bot_handle);
                return BtResult::Running;
            }
        }
    }

    BtResult::Running
}

/// Eat or drink `item`, and remember the bot sat down for it: whatever ends the meal stands it up
/// (`stand_up_after_loiter`).
fn sit_down_to<W: World + 'static>(ctx: &mut TickContext<'_, W>, item: playerbot_world::ItemId) {
    ctx.interface.use_item(item, ctx.bot_handle);
    ctx.blackboard.set(
        crate::engine::blackboard::Key::MealSeated,
        crate::engine::blackboard::Value::Bool(true),
    );
}

/// The meal is over: get up (`Success`). Nothing else stands a bot that ate where it stands (the
/// client never does for it), and a seated bot reads as still eating to everyone waiting on it —
/// the live stall: a led pull held "for 0x8FD to finish eating/drinking" long after the rogue was
/// full. upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp
/// `PlayerbotAI::DoNextAction` (`else if (aiInternalUpdateDelay < 1000)
/// bot->SetStandState(UNIT_STAND_STATE_STAND)` once the eat/drink wait is over)
fn meal_over<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    ctx.blackboard
        .clear(crate::engine::blackboard::Key::MealSeated);
    ctx.blackboard
        .clear(crate::engine::blackboard::Key::LastConsumeMs);
    ctx.interface
        .set_stand_state(crate::behaviours::free_time::rpg_town::STAND);
    BtResult::Success
}

/// Conjure a mana gem when the mage's bag holds none, so one is ready for combat. Casts the
/// highest known `Conjure Mana <Gem>` rank on self. Failure when a gem is already carried or no
/// rank is known. upstream: `NoManaGemTrigger` → `CastConjureManaGemAction`.
pub(crate) fn tick_conjure_mana_gem<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::mage::{CONJURE_MANA_GEM, MANA_GEM_ITEMS};
    if MANA_GEM_ITEMS
        .iter()
        .any(|&item| ctx.interface.has_item(playerbot_world::ItemId(item)))
    {
        return BtResult::Failure; // already carrying a gem
    }
    let Some(spell) = CONJURE_MANA_GEM
        .iter()
        .copied()
        .find(|&s| ctx.interface.knows_spell(s))
    else {
        return BtResult::Failure;
    };
    if ctx.interface.cast_spell(spell, ctx.bot_handle) {
        ctx.note_spell_cast(spell);
        ctx.monitor(format_args!("MAGE: conjure mana gem"));
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// Use the best mana gem in the mage's bag to restore mana. Failure when none is carried or the gem
/// is on cooldown (`use_item` returns false). upstream: `UseManaGemAction`.
pub(crate) fn tick_use_mana_gem<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::mage::MANA_GEM_ITEMS;
    for &item in MANA_GEM_ITEMS {
        let id = playerbot_world::ItemId(item);
        if ctx.interface.has_item(id) && ctx.interface.use_item(id, ctx.bot_handle) {
            ctx.monitor(format_args!("MAGE: use mana gem {item}"));
            return BtResult::Success;
        }
    }
    BtResult::Failure
}

/// Warlock: create a soulstone when the bag holds none, so one is ready to hand to an ally. Casts
/// the highest known `Create Soulstone` rank on self. Failure when one is already carried or no
/// rank is known. upstream: the "no soulstone" trigger → `CastCreateSoulstoneAction`.
pub(crate) fn tick_create_soulstone<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::warlock::{CREATE_SOULSTONE, SOULSTONE_ITEMS};
    if SOULSTONE_ITEMS
        .iter()
        .any(|&item| ctx.interface.has_item(playerbot_world::ItemId(item)))
    {
        return BtResult::Failure; // already carrying a soulstone
    }
    let Some(spell) = CREATE_SOULSTONE
        .iter()
        .copied()
        .find(|&s| ctx.interface.knows_spell(s))
    else {
        return BtResult::Failure;
    };
    if ctx.interface.cast_spell(spell, ctx.bot_handle) {
        ctx.note_spell_cast(spell);
        ctx.monitor(format_args!("WARLOCK: create soulstone"));
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// Warlock: use a carried soulstone on a healer/tank party member that lacks the resurrection buff,
/// as res insurance before a fight. Failure when no soulstone is carried or no eligible ally is in
/// range. upstream: `PartyMemberToSoulstone` (`FindSoulstoneTarget`) → `CastSoulstoneAction`.
pub(crate) fn tick_soulstone_ally<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::warlock::{SOULSTONE_ITEMS, SOULSTONE_RES_AURAS};
    use crate::engine::aura_helpers::has_any_rank;
    /// Class-capability role bits (`unit_role`): tank | heal — the allies worth stoning.
    const ROLE_TANK_HEAL: u8 = 0b011;
    /// Soulstone application range (yards) — the bot's spell range. upstream: `GetRange("spell")`.
    const SOULSTONE_RANGE: f32 = 30.0;

    let Some(item) = SOULSTONE_ITEMS
        .iter()
        .copied()
        .find(|&i| ctx.interface.has_item(playerbot_world::ItemId(i)))
    else {
        return BtResult::Failure; // no soulstone to hand out
    };
    let me = ctx.bot_handle;
    // Find a living healer/tank ally in range that isn't already soulstoned (immutable scan first).
    let ally = ctx.group_members().iter().copied().find(|&m| {
        m != 0
            && m != me
            && ctx.interface.unit_is_alive(m)
            && ctx.interface.unit_role(m) & ROLE_TANK_HEAL != 0
            && ctx.interface.unit_distance(m) <= SOULSTONE_RANGE
            && !has_any_rank(ctx.interface, m, SOULSTONE_RES_AURAS)
    });
    let Some(ally) = ally else {
        return BtResult::Failure;
    };
    if ctx.interface.use_item(playerbot_world::ItemId(item), ally) {
        ctx.monitor(format_args!("WARLOCK: soulstone ally 0x{ally:X}"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Forsaken: Cannibalize a nearby humanoid/undead corpse to recover HP/mana out of combat. A
/// self-channel that breaks on damage/movement, so it only runs out of combat. Knows-gated (the
/// Forsaken racial); Failure at near-full health or with no corpse in reach. upstream:
/// `CannibalizeTrigger` / `CastCannibalizeAction`.
pub(crate) fn tick_cannibalize<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// Cannibalize (the Forsaken racial).
    const CANNIBALIZE: SpellId = SpellId(20577);
    /// Don't bother above this HP fraction. upstream: `almostFullHealth`.
    const ALMOST_FULL: f32 = 0.90;
    if !ctx.interface.knows_spell(CANNIBALIZE)
        || ctx.self_hp_pct() >= ALMOST_FULL
        || !ctx.interface.cannibalize_corpse_nearby()
    {
        return BtResult::Failure;
    }
    if ctx.interface.cast_spell(CANNIBALIZE, ctx.bot_handle) {
        ctx.note_spell_cast(CANNIBALIZE);
        ctx.monitor(format_args!("FORSAKEN: cannibalize"));
        BtResult::Running
    } else {
        BtResult::Failure
    }
}
