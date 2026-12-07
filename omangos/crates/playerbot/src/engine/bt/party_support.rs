//! Party-support behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! Group-help leaves: protect a low-health ally, cast/maintain Fear Ward on the party and on an
//! incoming fear, free a rooted ally, hand out conjured food/water, and conjure for the party.
//! Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{UnitHandle, World};

use super::mage_conjure_spell;

/// Paladin: Blessing of Protection a low-HP party member an enemy is attacking — emergency
/// physical immunity. Knows-gated; targets a living party member below the HP threshold (tank 10%,
/// others 30%) within range that a nearby hostile is targeting and that lacks Forbearance; picks
/// the lowest-HP such ally. upstream: `ProtectPartyMemberTrigger` / `PartyMemberToProtect`
/// (the warrior Intervene branch is TBC and out of scope; the `BoF` "remove roots" sibling needs
/// root/snare aura-type detection the seam lacks).
pub(crate) fn tick_protect_low_ally<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::paladin::{BLESSING_OF_PROTECTION, FORBEARANCE};
    /// Tank|heal role bits (`unit_role`).
    const ROLE_TANK: u8 = 0b001;
    /// `BoP` range (yards). upstream: `GetRange("spell")`.
    const BOP_RANGE: f32 = 30.0;
    /// HP fractions: a tank is only worth saving under 10%, anyone else under 30%.
    const TANK_PCT: f32 = 0.10;
    const OTHER_PCT: f32 = 0.30;

    if !ctx.interface.knows_spell(BLESSING_OF_PROTECTION) {
        return BtResult::Failure;
    }
    let me = ctx.bot_handle;
    let enemies = ctx.interface.get_nearby_units(BOP_RANGE, true);
    // Lowest-HP eligible ally: alive, below its role threshold, in range, not Forbearance-locked,
    // and currently the victim of a nearby hostile.
    let mut best: Option<(u64, f32)> = None;
    for member in ctx.group_members().iter().copied() {
        if member == 0 || member == me || !ctx.interface.unit_is_alive(member) {
            continue;
        }
        let hp = ctx.interface.unit_hp_pct(member);
        let limit = if ctx.interface.unit_role(member) & ROLE_TANK != 0 {
            TANK_PCT
        } else {
            OTHER_PCT
        };
        if hp >= limit
            || ctx.interface.unit_distance(member) > BOP_RANGE
            || ctx.interface.has_aura(member, FORBEARANCE)
            || !enemies
                .iter()
                .any(|&enemy| ctx.interface.unit_current_target(enemy) == member)
        {
            continue;
        }
        if best.is_none_or(|(_, best_hp)| hp < best_hp) {
            best = Some((member, hp));
        }
    }
    let Some((ally, _)) = best else {
        return BtResult::Failure;
    };
    if ctx.interface.cast_spell(BLESSING_OF_PROTECTION, ally) {
        ctx.note_spell_cast(BLESSING_OF_PROTECTION);
        ctx.monitor(format_args!(
            "PALADIN: blessing of protection on 0x{ally:X}"
        ));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// The party member (self first) that should receive Fear Ward: alive, in range, and lacking it.
/// `None` when everyone in range is already warded. upstream: `CastFearWardAction`'s target scan.
fn fear_ward_target<W: World + 'static>(ctx: &TickContext<'_, W>) -> Option<UnitHandle> {
    use crate::data::spells::vanilla::priest::FEAR_WARD;
    /// Fear Ward range (yards) — the bot's spell range. upstream: `GetRange("spell")`.
    const FEAR_WARD_RANGE: f32 = 30.0;
    let me = ctx.bot_handle;
    std::iter::once(me)
        .chain(
            ctx.group_members()
                .iter()
                .copied()
                .filter(|&h| h != 0 && h != me),
        )
        .find(|&h| {
            ctx.interface.unit_is_alive(h)
                && !ctx.interface.has_aura(h, FEAR_WARD)
                && (h == me || ctx.interface.unit_distance(h) <= FEAR_WARD_RANGE)
        })
}

/// Cast Fear Ward on `target`, logging and stamping the cooldown on success.
fn cast_fear_ward<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    target: UnitHandle,
) -> BtResult {
    use crate::data::spells::vanilla::priest::FEAR_WARD;
    if ctx.interface.cast_spell(FEAR_WARD, target) {
        ctx.note_spell_cast(FEAR_WARD);
        ctx.monitor(format_args!("PRIEST: fear ward on 0x{target:X}"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Dwarf priest: keep Fear Ward (single rank, 6346) on a party member (self included) that lacks
/// it. Knows-gated so only dwarf priests act. Failure when not known or everyone in range already
/// has it. upstream: `FearWardTrigger` / `CastFearWardAction` (the proactive "buff targets" half).
pub(crate) fn tick_fear_ward_party<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::priest::FEAR_WARD;
    if !ctx.interface.knows_spell(FEAR_WARD) {
        return BtResult::Failure; // dwarf-priest only
    }
    let Some(target) = fear_ward_target(ctx) else {
        return BtResult::Failure;
    };
    cast_fear_ward(ctx, target)
}

/// Dwarf priest reactive: when an attacker is mid-casting a fear spell, immediately pre-ward an
/// unwarded ally (bypassing the proactive throttle). upstream: `TargetOfFearCastTrigger` (an
/// attacker casting a `SPELL_AURA_MOD_FEAR` spell) → `CastFearWardAction`.
pub(crate) fn tick_fear_ward_incoming<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    use crate::data::spells::vanilla::priest::FEAR_WARD;
    if !ctx.interface.knows_spell(FEAR_WARD) {
        return BtResult::Failure; // dwarf-priest only
    }
    // upstream `TargetOfCastedAuraTypeTrigger`: any attacker mid-casting (generic or channeled) a
    // spell whose effect applies the fear aura.
    let fear_incoming = ctx.attackers.iter().copied().any(|a| {
        ctx.interface.unit_is_casting(a)
            && ctx
                .interface
                .spell_applies_fear(ctx.interface.unit_casting_spell_id(a))
    });
    if !fear_incoming {
        return BtResult::Failure;
    }
    let Some(target) = fear_ward_target(ctx) else {
        return BtResult::Failure;
    };
    cast_fear_ward(ctx, target)
}

/// Paladin: Blessing of Freedom a rooted or snared group member (self included). upstream:
/// `PartyMemberRootedTrigger` → `CastBlessingOfFreedomOnPartyAction` over `PartyMemberToRemoveRoots`.
pub(crate) fn tick_free_rooted_ally<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::paladin::BLESSING_OF_FREEDOM;
    if ctx.class != crate::bot::state::PlayerClass::Paladin {
        return BtResult::Failure;
    }
    if !ctx.interface.knows_spell(BLESSING_OF_FREEDOM) {
        return BtResult::Failure;
    }
    let member = ctx.interface.bot_rooted_party_member();
    if member == 0 || ctx.interface.has_aura(member, BLESSING_OF_FREEDOM) {
        return BtResult::Failure; // nobody rooted, or already freed
    }
    if ctx.interface.can_cast(BLESSING_OF_FREEDOM, member)
        && ctx.interface.cast_spell(BLESSING_OF_FREEDOM, member)
    {
        ctx.note_spell_cast(BLESSING_OF_FREEDOM);
        ctx.monitor(format_args!("PALADIN: blessing of freedom on 0x{member:X}"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Map a `Conjure Food` / `Conjure Water` spell id to the exact conjured item id it creates.
fn conjured_item_for_spell(spell: playerbot_world::SpellId) -> Option<u32> {
    match spell.raw() {
        // Conjure Food ranks 1..=7
        587 => Some(5349),    // Conjured Muffin
        597 => Some(1113),    // Conjured Bread
        990 => Some(1114),    // Conjured Rye
        6129 => Some(1487),   // Conjured Pumpernickel
        10144 => Some(8075),  // Conjured Sourdough
        10145 => Some(8076),  // Conjured Sweet Roll
        28612 => Some(22895), // Conjured Cinnamon Roll
        // Conjure Water ranks 1..=7
        5504 => Some(5350),  // Conjured Water
        5505 => Some(2288),  // Conjured Fresh Water
        5506 => Some(2136),  // Conjured Purified Water
        6127 => Some(3772),  // Conjured Spring Water
        10138 => Some(8077), // Conjured Mineral Water
        10139 => Some(8078), // Conjured Sparkling Water
        10140 => Some(8079), // Conjured Crystal Water
        _ => None,
    }
}

/// Mage: hand a conjured food/water stack to a nearby party member that has none. Prefers the
/// conjured item matching the mage's highest learned conjure rank (falling back to any conjured
/// item when the mage's spellbook isn't populated, e.g. unit tests) so a leveled mage never
/// hands out leftover low-level muffins/bread.
pub(crate) fn tick_give_conjured<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    food: bool,
) -> BtResult {
    use crate::data::spells::vanilla::mage::{CONJURED_FOOD_ITEMS, CONJURED_WATER_ITEMS};
    /// Hand-off range (yards). upstream: the party-member proximity used by the give actions.
    const GIVE_RANGE: f32 = 30.0;
    /// A conjured stack is 20; share at most a stack so the mage keeps re-conjuring cheaply.
    const SHARE_MAX: u32 = 20;
    let best_item = mage_conjure_spell(ctx, food).and_then(conjured_item_for_spell);
    let single;
    let items: &[u32] = if let Some(best) = best_item {
        single = [best];
        &single
    } else if food {
        CONJURED_FOOD_ITEMS
    } else {
        CONJURED_WATER_ITEMS
    };
    // Pick the conjured stack the mage actually carries.
    let Some(give_id) = items
        .iter()
        .copied()
        .find(|&i| ctx.interface.item_count_in_bags(playerbot_world::ItemId(i)) > 0)
    else {
        return BtResult::Failure;
    };
    let receiver = ctx.interface.party_member_lacking_item(items, GIVE_RANGE);
    if receiver == 0 {
        return BtResult::Failure;
    }
    let amount = ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(give_id))
        .min(SHARE_MAX);
    if ctx
        .interface
        .bot_give_shared_item(receiver, give_id, amount)
    {
        ctx.monitor(format_args!(
            "MAGE: give conjured {give_id} to 0x{receiver:X}"
        ));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Mage: conjure a food/water stack for the party. Fires only when a nearby member lacks the
/// mage's current-rank conjured item *and* the mage isn't already carrying a shareable stack of it
/// (so `GiveConjured` can hand it over, instead of being blocked by leftover low-level bread).
/// upstream: `PartyMemberWithoutFood`/`PartyMemberWithoutWater` → `CastConjureFood`/`WaterAction`.
pub(crate) fn tick_conjure_for_party<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    food: bool,
) -> BtResult {
    /// Party-member proximity for the "needs food" scan (matches `tick_give_conjured`).
    const GIVE_RANGE: f32 = 30.0;
    /// A conjured stack is 20; don't conjure more once the mage can already share a full stack.
    const SHARE_MAX: u32 = 20;
    if ctx.class != crate::bot::state::PlayerClass::Mage {
        return BtResult::Failure;
    }
    let Some(spell) = mage_conjure_spell(ctx, food) else {
        return BtResult::Failure;
    };
    let Some(best_item) = conjured_item_for_spell(spell) else {
        return BtResult::Failure;
    };
    // Discard obsolete lower-rank conjured food/water left over from earlier levels so it never
    // clogs the mage's bags or gets handed out.
    let all_ranks = if food {
        crate::data::spells::vanilla::mage::CONJURED_FOOD_ITEMS
    } else {
        crate::data::spells::vanilla::mage::CONJURED_WATER_ITEMS
    };
    for &old in all_ranks {
        if old != best_item
            && ctx
                .interface
                .item_count_in_bags(playerbot_world::ItemId(old))
                > 0
        {
            ctx.interface.destroy_item(playerbot_world::ItemId(old));
        }
    }
    // Only conjure when someone actually lacks the mage's current-rank conjured food/water.
    if ctx
        .interface
        .party_member_lacking_item(&[best_item], GIVE_RANGE)
        == 0
    {
        return BtResult::Failure;
    }
    // Already holding enough of our current rank to give → let `GiveConjured` hand it over.
    if ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(best_item))
        >= SHARE_MAX
    {
        return BtResult::Failure;
    }
    if ctx.interface.cast_spell(spell, ctx.bot_handle) {
        ctx.note_spell_cast(spell);
        ctx.monitor(format_args!(
            "MAGE: conjure {} for the party",
            if food { "food" } else { "water" }
        ));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}
