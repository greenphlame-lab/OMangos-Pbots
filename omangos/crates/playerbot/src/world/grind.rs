use crate::Seq;
/// Grind mode — autonomously find and kill mobs.
///
/// Target selection: find level-appropriate, attackable mobs nearby.
use crate::engine::bt::Bt::{self, GrindTarget, InCombat};
use playerbot_world::{SpellId, UnitHandle, World};

#[must_use]
pub fn grind_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(InCombat.not(), Bt::throttle(2_000, GrindTarget))
}

/// `CREATURE_TYPE_CRITTER` — rabbits/squirrels/frogs: attackable but no XP or loot, never ground.
const CREATURE_TYPE_CRITTER: u8 = 8;

/// Grind level band above the bot: engage mobs above its Vanilla grey cutoff (`gray_level(my_level)`,
/// so bots only grind XP-giving green/yellow/orange mobs) up to `LEVEL_ABOVE` over its level.
/// upstream: `GrindTargetValue`'s level filter + `MaNGOS::XP::GetGrayLevel`.
const LEVEL_ABOVE: u8 = 2;

/// `SPELL_ID_PASSIVE_RESURRECTION_SICKNESS`.
const RESURRECTION_SICKNESS: SpellId = SpellId(15007);
/// upstream `can fight equal`: durability strictly above 20%.
const MIN_ELITE_DURABILITY: u8 = 20;

/// Whether the bot is fit to take on elite mobs — the upstream `can fight elite`: it can fight at
/// all (gear above 20% durability and not resurrection-sick — `can fight equal`) AND is in a group.
/// A solo or broken-down bot returns false and grinds only normal mobs.
///
/// The upstream additionally requires every group member to be fit, following, and not needing to
/// vendor; those need per-member durability reads the seam lacks, so this uses the bot's own
/// fitness plus group membership — enough to stop a solo bot from suiciding into elites.
/// upstream: `CanFightEqualValue` / `CanFightEliteValue`.
#[must_use]
pub fn can_fight_elite<W: World + ?Sized>(world: &W, bot: UnitHandle, group_size: u8) -> bool {
    let can_fight_equal = world.bot_durability_pct() > MIN_ELITE_DURABILITY
        && !world.has_aura(bot, RESURRECTION_SICKNESS);
    can_fight_equal && group_size > 1
}

/// Whether `unit` is a mob this bot should grind: attackable, within the level band, and — unless
/// the bot can take elites — not an elite. The single source of truth for "is this a grind target",
/// shared by the combat-side grind picker, the local-work belief, and the travel planner's
/// grind-relocation suppression, so all three agree on what counts as local grind work.
#[must_use]
pub fn is_grindable_mob<W: World + ?Sized>(
    world: &W,
    unit: UnitHandle,
    my_level: u8,
    take_elites: bool,
) -> bool {
    // Grinding is the one arm that opens on an uninvolved NEUTRAL mob (boars and most wildlife),
    // so it asks the broad `can_attack`, not the in-combat-only `is_attackable` the assist/RTI
    // pickers use. upstream: `GrindTargetValue` admits any `PossibleTargetsValue`-valid unit.
    if !world.can_attack(unit) {
        return false;
    }
    // Critters (rabbits, squirrels, frogs — `CREATURE_TYPE_CRITTER`) are attackable but worthless:
    // no XP, no loot. Since "attackable" includes neutrals, they'd otherwise slip into the grind
    // band; a real player never farms them, so skip them. upstream: grind pickers ignore critters.
    if world.unit_creature_type(unit) == CREATURE_TYPE_CRITTER {
        return false;
    }
    if !take_elites && world.unit_creature_rank(unit) > 0 {
        return false;
    }
    let level = world.get_unit_level(unit);
    let min_xp_level = crate::world::wild::gray_level(my_level).saturating_add(1);
    level >= min_xp_level && level <= my_level.saturating_add(LEVEL_ABOVE)
}

/// Whether any unit in `nearby` is a grindable mob for this bot — i.e. there is real grind work
/// underfoot, so the bot should fight in place rather than travel off to a distant grind spot.
#[must_use]
pub fn has_grindable_mob<W: World + ?Sized>(
    world: &W,
    nearby: &[UnitHandle],
    my_level: u8,
    take_elites: bool,
) -> bool {
    nearby
        .iter()
        .any(|&u| is_grindable_mob(world, u, my_level, take_elites))
}
