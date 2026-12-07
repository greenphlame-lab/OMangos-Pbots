//! Combat control / utility behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! Reactive combat-control leaves: interrupt a caster (self + enemy healer), debuff an off-target
//! attacker, snare a fleeing target, dispel/cleanse harmful auras, and resurrect a dead ally. The
//! spell-id consts they use stay shared in `bt.rs`. Byte-identical: the items move verbatim from
//! `bt.rs`.

use crate::bot::state::PlayerClass;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

use super::{
    ABOLISH_POISON, ANCESTRAL_SPIRIT, CLEANSE, CURE_DISEASE_PRIEST, CURE_DISEASE_SHAMAN,
    CURE_POISON, DISPEL_MAGIC, DispelSchool, REBIRTH, REDEMPTION, REMOVE_CURSE, REMOVE_CURSE_DRUID,
    RESURRECTION, SPELL_LOCK_R1, SPELL_LOCK_R2, class_interrupt_spells,
    pick_rez_target_by_priority,
};

pub(crate) fn tick_interrupt<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    if !ctx.interface.is_casting_interruptible(target) {
        return BtResult::Failure;
    }
    // Warlock Felhunter Spell Lock: a warlock has NO personal interrupt, so the
    // pet's Spell Lock IS the interrupt. Try each rank; the FFI rejects a rank
    // the pet doesn't know or that's on cooldown. It's a pet cast, so it costs
    // the bot no GCD — don't touch `ctx.timers`.
    if ctx.class == PlayerClass::Warlock && ctx.interface.has_pet() && ctx.interface.pet_is_alive()
    {
        for &sl in &[SPELL_LOCK_R2, SPELL_LOCK_R1] {
            if ctx.interface.cast_pet_spell(sl, target) {
                ctx.monitor(format_args!(
                    "REACTIVE: Pet Spell Lock interrupt on 0x{target:X}"
                ));
                return BtResult::Success;
            }
        }
    }
    let spells = class_interrupt_spells(ctx.class);
    if spells.is_empty() {
        return BtResult::Failure;
    }
    for &spell in spells {
        if ctx.interface.can_cast(spell, target) && ctx.interface.cast_spell(spell, target) {
            ctx.note_spell_cast(spell);
            let name = ctx.spell_name(spell);
            ctx.monitor(format_args!("REACTIVE: Interrupt {name} on 0x{target:X}"));
            return BtResult::Success;
        }
    }
    let Some(&first_spell) = spells.first() else {
        return BtResult::Failure;
    };
    let name = ctx.spell_name(first_spell);
    let can = ctx.interface.can_cast(first_spell, target);
    let dist = ctx.interface.unit_distance(target);
    ctx.monitor(format_args!(
        "REACTIVE: Interrupt {name} FAIL can_cast={can} dist={dist:.1}y on 0x{target:X}",
    ));
    BtResult::Failure
}

/// Interrupt a nearby enemy *other than the current target* that is mid-cast on a positive
/// (heal/buff) spell — an enemy healer — using the bot's class interrupt. The current target's own
/// cast is handled by [`tick_interrupt`]; this catches the off-target healer the bot would otherwise
/// ignore. `can_cast` enforces interrupt range/cooldown, so it only fires when actually in range.
///
/// upstream: `InterruptEnemyHealerTrigger` + `EnemyHealerTargetValue` (possible-attack-targets in
/// spell range, interruptible, current generic/channeled spell `IsPositiveSpell`).
pub(crate) fn tick_interrupt_enemy_healer<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    /// Hostile scan radius (yards) — the bot's spell range; `can_cast` then enforces the actual
    /// per-interrupt range. upstream: `GetRange("spell")` (`SpellDistance`, 25y) — kept a touch wider.
    const ENEMY_HEALER_SCAN_RANGE: f32 = 30.0;
    let spells = class_interrupt_spells(ctx.class);
    if spells.is_empty() {
        return BtResult::Failure;
    }
    let current = ctx.current_target();
    // Scan nearby hostiles; `is_casting_interruptible` keeps only SILENCE-preventable casts and
    // `is_casting_positive` keeps only heals/buffs — together the "enemy healer" predicate.
    let healers = ctx
        .interface
        .get_nearby_units(ENEMY_HEALER_SCAN_RANGE, true);
    for &healer in &healers {
        if Some(healer) == current
            || !ctx.interface.is_casting_interruptible(healer)
            || !ctx.interface.is_casting_positive(healer)
        {
            continue;
        }
        for &spell in spells {
            if ctx.interface.can_cast(spell, healer) && ctx.interface.cast_spell(spell, healer) {
                ctx.note_spell_cast(spell);
                let name = ctx.spell_name(spell);
                ctx.monitor(format_args!(
                    "REACTIVE: Interrupt enemy healer {name} on 0x{healer:X}"
                ));
                return BtResult::Success;
            }
        }
    }
    BtResult::Failure
}

/// Spread a debuff to a second attacker: cast `cast` on an attacker other than the current target
/// that lacks every rank in `ranks` (so the bot's Hunter's Mark / sting / dot isn't only on the
/// focus target). `can_cast` enforces range/cooldown/resources. upstream:
/// `DebuffOnAttackerTrigger` + `AttackerWithoutAuraTargetValue` (possible-attack-targets within
/// spell range, not the current target, lacking the aura).
pub(crate) fn tick_debuff_off_target_attacker<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    cast: SpellId,
    ranks: &[SpellId],
) -> BtResult {
    let current = ctx.current_target();
    // Scan immutably for a castable off-target attacker lacking the debuff, then cast.
    let target = ctx.attackers.iter().copied().find(|&unit| {
        Some(unit) != current
            && !ranks.iter().any(|&r| ctx.interface.has_aura(unit, r))
            && ctx.interface.can_cast(cast, unit)
    });
    let Some(unit) = target else {
        return BtResult::Failure;
    };
    if ctx.interface.cast_spell(cast, unit) {
        ctx.note_spell_cast(cast);
        let name = ctx.spell_name(cast);
        ctx.monitor(format_args!("DEBUFF SPREAD: {name} on 0x{unit:X}"));
        return BtResult::Success;
    }
    BtResult::Failure
}

/// The bot's class snare spell `(cast, ranks)`: the one it puts on a fleeing or chasing attacker.
/// upstream: the per-class `SnareTargetTrigger` registrations (HammerOfJustice/EntanglingRoots/
/// ConcussiveShot/FrostShock) and the warlock's Curse of Exhaustion; the warrior's, mage's,
/// rogue's and priest's are design §16 D40.
pub(crate) fn class_snare(class: PlayerClass) -> Option<(SpellId, &'static [SpellId])> {
    use crate::engine::aura_helpers::{
        CONCUSSIVE_SHOT_RANKS, CURSE_OF_EXHAUSTION_RANKS, ENTANGLING_ROOTS_RANKS,
        FROST_SHOCK_RANKS, FROSTBOLT_RANKS, GOUGE_RANKS, HAMMER_OF_JUSTICE_RANKS, HAMSTRING_RANKS,
        MIND_FLAY_RANKS,
    };
    // The cast id is the highest rank in each table (the codebase's max-rank-constant convention,
    // as with `DebuffOffTargetAttacker(HUNTERS_MARK, …)`); `can_cast` gates it by what the bot knows.
    let table = match class {
        PlayerClass::Hunter => CONCUSSIVE_SHOT_RANKS,
        PlayerClass::Druid => ENTANGLING_ROOTS_RANKS,
        PlayerClass::Paladin => HAMMER_OF_JUSTICE_RANKS,
        PlayerClass::Warlock => CURSE_OF_EXHAUSTION_RANKS,
        PlayerClass::Shaman => FROST_SHOCK_RANKS,
        // Not upstream's (design §16 D40): the classes its `SnareTargetTrigger` leaves out get
        // their own way to stop a runner.
        PlayerClass::Warrior => HAMSTRING_RANKS,
        PlayerClass::Mage => FROSTBOLT_RANKS,
        PlayerClass::Rogue => GOUGE_RANKS,
        PlayerClass::Priest => MIND_FLAY_RANKS,
        // No death knight in 1.12.
        PlayerClass::DeathKnight => return None,
    };
    table.last().map(|&cast| (cast, table))
}

/// Snare a fleeing or chasing attacker. upstream `SnareTargetValue`: scan the possible attack
/// targets for an in-range enemy that is fleeing, or moving while it chases a victim (a runner or a
/// kiter), and apply the class snare if it isn't already snared. The current target is eligible —
/// upstream returns the first matching attacker regardless of focus.
pub(crate) fn tick_snare_fleeing_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    let Some((cast, ranks)) = class_snare(ctx.class) else {
        return BtResult::Failure;
    };
    // A rooted/stunned unit can't flee or chase, so the movement test already excludes it — no
    // explicit root/stun aura check is needed (upstream guards those, but they imply !moving).
    // Only a unit already fighting the party (S, 2026-12-06: a druid in S's party rooted mobs that
    // were never going to aggro). A runner counts when it is the bot's own kill target; a chaser
    // when its victim is the party, and not the tank holding it on purpose.
    // upstream: `SnareTargetValue` walks `"attackers"` (units in combat with the group) and skips a
    // chaser whose victim is a tank.
    let current = ctx.current_target().unwrap_or(0);
    let focus = ctx.settings.focus_target.unwrap_or(0);
    let tank = ctx.group_tank().unwrap_or(0);
    let target = ctx.attackers.iter().copied().find(|&unit| {
        let fleeing = ctx.interface.unit_is_fleeing(unit)
            && ctx.interface.unit_in_combat(unit)
            && (unit == current || unit == focus || ctx.engaged_with_party(unit));
        let chasing = ctx.interface.unit_is_moving(unit)
            && ctx.engaged_with_party(unit)
            && ctx.interface.unit_current_target(unit) != tank;
        (fleeing || chasing)
            && !ranks.iter().any(|&r| ctx.interface.has_aura(unit, r))
            && ctx.interface.can_cast(cast, unit)
    });
    let Some(unit) = target else {
        return BtResult::Failure;
    };
    if ctx.interface.cast_spell(cast, unit) {
        ctx.note_spell_cast(cast);
        let name = ctx.spell_name(cast);
        ctx.monitor(format_args!("SNARE: {name} on fleeing/chasing 0x{unit:X}"));
        return BtResult::Success;
    }
    BtResult::Failure
}

pub(crate) fn tick_dispel<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // The (dispel-type mask, cure spell) pairs the bot's class can cast, in priority order. Each
    // scan is restricted to the cure's own type so the cast actually removes the debuff: previously
    // this scanned `Any` and cast ONE fixed spell, so e.g. a Mage cast Remove Curse on a magic
    // debuff — curing nothing while the "needs dispel" trigger stayed true and re-cast every second,
    // draining mana. It also gives Priest/Druid/Shaman their SECOND cure (disease / curse / disease),
    // which the single-spell version never reached. Paladin's Cleanse covers three types in one cast.
    // upstream: the per-class type-specific cure triggers (`PartyMemberToDispel` + `canDispel`).
    let cures: &[(u8, SpellId)] = match ctx.class {
        PlayerClass::Priest => &[
            (DispelSchool::Magic.mask(), DISPEL_MAGIC),
            (DispelSchool::Disease.mask(), CURE_DISEASE_PRIEST),
        ],
        PlayerClass::Paladin => &[(
            DispelSchool::Magic.mask() | DispelSchool::Poison.mask() | DispelSchool::Disease.mask(),
            CLEANSE,
        )],
        PlayerClass::Druid => &[
            (DispelSchool::Poison.mask(), ABOLISH_POISON),
            (DispelSchool::Curse.mask(), REMOVE_CURSE_DRUID),
        ],
        PlayerClass::Mage => &[(DispelSchool::Curse.mask(), REMOVE_CURSE)],
        PlayerClass::Shaman => &[
            (DispelSchool::Poison.mask(), CURE_POISON),
            (DispelSchool::Disease.mask(), CURE_DISEASE_SHAMAN),
        ],
        _ => return BtResult::Failure,
    };
    for &(mask, spell) in cures {
        let Some((member, debuff_id)) = ctx.interface.find_dispellable_target(mask) else {
            continue;
        };
        if ctx.interface.can_cast(spell, member) && ctx.interface.cast_spell(spell, member) {
            ctx.note_spell_cast(spell);
            let name = ctx.spell_name(spell);
            ctx.monitor(format_args!(
                "REACTIVE: Dispel {name} on 0x{member:X} (debuff={debuff_id})",
            ));
            return BtResult::Success;
        }
    }
    BtResult::Failure
}

pub(crate) fn tick_resurrect<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// Resurrect-spell cast range (yards). An out-of-range corpse on this map pulls the healer
    /// closer; an off-map member reads as `f32::MAX` and is skipped entirely.
    const REZ_RANGE: f32 = 30.0;
    /// Maximum same-map distance (yards) to walk toward a dead party member to resurrect them.
    /// Kept tight (45 yd, just outside 30 yd rez range) so a healer does not wander across a
    /// dungeon and body-pull packs.
    const REZ_APPROACH_RANGE: f32 = 45.0;
    let base_spell = match ctx.class {
        PlayerClass::Priest => RESURRECTION,
        PlayerClass::Paladin => REDEMPTION,
        PlayerClass::Druid => REBIRTH,
        PlayerClass::Shaman => ANCESTRAL_SPIRIT,
        _ => return BtResult::Failure,
    };
    if base_spell != REBIRTH && ctx.in_combat() {
        return BtResult::Failure;
    }
    if ctx.self_is_casting() || ctx.self_is_channeling() {
        return BtResult::Failure;
    }

    // Prefer an assignments-aware priority target (healers first,
    // then tanks, then DPS). Fall back to the C++ finder when the
    // group has no populated roster or none of the prioritized
    // members are actually dead right now.
    let dead = pick_rez_target_by_priority(ctx).or_else(|| ctx.interface.find_dead_party_member());
    let Some(dead) = dead else {
        return BtResult::Failure;
    };
    // Only cast at a corpse actually within range on THIS map. `unit_distance` reads `f32::MAX` for an
    // off-map member, and `can_cast` checks only caster-side readiness (not the target). Without this,
    // a follower on another continent than its master reads the master — alive, just off-map — as a
    // dead party member (`!unit_is_alive` is true for an absent unit) and casts Resurrection at him
    // every tick, targetless, forever. A bot never moves mid-cast, so the loop freezes it and it never
    // travels to the master. If the corpse is on this map just outside 30y, walk into range first.
    let dist = ctx.interface.unit_distance(dead);
    if dist > REZ_RANGE {
        if !ctx.in_combat() && dist < REZ_APPROACH_RANGE {
            let pos = ctx.interface.unit_position(dead);
            ctx.interface.move_to(pos.x, pos.y, pos.z);
            return BtResult::Running;
        }
        return BtResult::Failure;
    }
    let spell = ctx.interface.highest_known_rank(base_spell);
    if ctx.interface.can_cast(spell, dead) && ctx.interface.cast_spell(spell, dead) {
        ctx.note_spell_cast(spell);
        let name = ctx.spell_name(spell);
        ctx.monitor(format_args!("REACTIVE: Resurrect {name} on 0x{dead:X}"));
        return BtResult::Success;
    }
    BtResult::Failure
}
