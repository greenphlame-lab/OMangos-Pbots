//! Shared spell ids (interrupts, dispels, resurrections, threat dumps) and the class tables over them.

use crate::bot::state::PlayerClass;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, UnitHandle, World};

/// Classify a `WoW` `class_id` as melee or ranged for formation positioning.
/// Warrior(1), Paladin(2), Rogue(4), Shaman(7), Druid(11) → melee.
/// Hunter(3), Priest(5), Mage(8), Warlock(9) → ranged.
pub(crate) fn is_melee_class(class_id: u8) -> bool {
    matches!(class_id, 1 | 2 | 4 | 7 | 11)
}

// ── Consumables ─────────────────────────────────────────────────────────────

/// Find the highest-rank conjure food/water spell the mage knows.
/// `food` = true → Conjure Food, false → Conjure Water.
pub(crate) fn mage_conjure_spell<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    food: bool,
) -> Option<playerbot_world::SpellId> {
    use crate::data::spells::vanilla::mage::{CONJURE_FOOD, CONJURE_WATER};
    let list = if food { CONJURE_FOOD } else { CONJURE_WATER };
    list.iter().copied().find(|&s| ctx.interface.knows_spell(s))
}

// ── Buffing ─────────────────────────────────────────────────────────────────

// ── Combat barks — the `say` strategy (upstream SayStrategy) ─────────────────

// ── PvP — attack a nearby enemy player (the `pvp` strategy) ──────────────────

// ── Reactive combat ─────────────────────────────────────────────────────────

// Interrupt spells per class
pub(super) const KICK: SpellId = SpellId(1766);
pub(super) const PUMMEL: SpellId = SpellId(6552);
pub(super) const SHIELD_BASH_INTERRUPT: SpellId = SpellId(11972);
pub(super) const COUNTERSPELL: SpellId = SpellId(2139);
pub(super) const EARTH_SHOCK: SpellId = SpellId(8042);
pub(super) const FERAL_CHARGE: SpellId = SpellId(16979);
pub(super) const BASH: SpellId = SpellId(5211); // druid bear-form interrupt (in melee)
pub(super) const HAMMER_OF_JUSTICE: SpellId = SpellId(853); // paladin stun-interrupt
pub(super) const MIND_FREEZE: SpellId = SpellId(47528); // wotlk DK interrupt
pub(super) const WIND_SHEAR: SpellId = SpellId(57994); // wotlk shaman interrupt
// Warlock Felhunter Spell Lock — the only interrupt a warlock has, cast BY the
// pet. Two ranks; the pet knows whichever its level grants, so try max first.
pub(crate) const SPELL_LOCK_R2: SpellId = SpellId(19647);
pub(crate) const SPELL_LOCK_R1: SpellId = SpellId(19244);
// Hunter Silencing Shot (wotlk Marksmanship talent) — a ranged interrupt.
// `can_cast`/`HasSpell` gates it to talented wotlk hunters; harmless elsewhere.
pub(super) const SILENCING_SHOT: SpellId = SpellId(34490);

// Dispel spells per class. Each class can cure a fixed set of dispel TYPES; a cure must be cast
// against a debuff of the type it actually removes (a wrong-type cast removes nothing and burns mana
// in the reactive loop), so `tick_dispel` pairs each cure with its dispel-type mask.
pub(crate) const DISPEL_MAGIC: SpellId = SpellId(988); // Priest — Magic
pub(crate) const CURE_DISEASE_PRIEST: SpellId = SpellId(528); // Priest — Disease
pub(crate) const CLEANSE: SpellId = SpellId(4987); // Paladin — Magic + Poison + Disease
pub(crate) const CURE_POISON: SpellId = SpellId(526); // Shaman/Druid — Poison
pub(crate) const CURE_DISEASE_SHAMAN: SpellId = SpellId(2870); // Shaman — Disease
pub(crate) const REMOVE_CURSE: SpellId = SpellId(475); // Mage — Curse
pub(crate) const ABOLISH_POISON: SpellId = SpellId(2893); // Druid — Poison
pub(crate) const REMOVE_CURSE_DRUID: SpellId = SpellId(2782); // Druid — Curse

// Resurrect spells per class
pub(crate) const RESURRECTION: SpellId = SpellId(2006);
pub(crate) const REDEMPTION: SpellId = SpellId(7328);
pub(crate) const REBIRTH: SpellId = SpellId(20484);
pub(crate) const ANCESTRAL_SPIRIT: SpellId = SpellId(2008);

// Threat management
pub(crate) const FADE: SpellId = SpellId(586);
pub(crate) const FEIGN_DEATH: SpellId = SpellId(5384);
pub(crate) const VANISH: SpellId = SpellId(1856);
pub(crate) const SOULSHATTER: SpellId = SpellId(29858);

/// Per-class interrupt spells, in try order. Shared by the reactive interrupt
/// (`tick_interrupt`) and encounter trash mechanics (e.g. interrupting a
/// Molten Core Flamewaker Priest's heal). `can_cast` gates by known-spell,
/// cooldown, and range, so wotlk-only entries are harmless on vanilla.
pub(crate) fn class_interrupt_spells(class: PlayerClass) -> &'static [SpellId] {
    match class {
        PlayerClass::Rogue => &[KICK],
        // Warriors have two interrupts: Shield Bash (Battle/Defensive Stance)
        // and Pummel (Berserker Stance). Try both.
        PlayerClass::Warrior => &[SHIELD_BASH_INTERRUPT, PUMMEL],
        PlayerClass::Mage => &[COUNTERSPELL],
        // Wind Shear (wotlk) preferred over Earth Shock — instant, short CD,
        // no school lockout. Vanilla shamans fall through to Earth Shock.
        PlayerClass::Shaman => &[WIND_SHEAR, EARTH_SHOCK],
        // Bash works in melee (bear form); Feral Charge is a ranged gap-closer.
        PlayerClass::Druid => &[BASH, FERAL_CHARGE],
        // PlayerBots HammerOfJusticeInterruptSpellTrigger — HoJ stuns through casts.
        PlayerClass::Paladin => &[HAMMER_OF_JUSTICE],
        PlayerClass::DeathKnight => &[MIND_FREEZE],
        // Silencing Shot is a wotlk MM-talent ranged interrupt; the only
        // interrupt a hunter has. Gated to those who know it by `can_cast`.
        PlayerClass::Hunter => &[SILENCING_SHOT],
        _ => &[],
    }
}

/// Walk the shared `EncounterAssignments` roster in rez priority
/// order and return the first member that is actually dead. Returns
/// `None` when assignments aren't populated or the whole roster is
/// alive — the caller falls back to `find_dead_party_member`.
pub(crate) fn pick_rez_target_by_priority<W: World + 'static>(
    ctx: &TickContext<'_, W>,
) -> Option<UnitHandle> {
    let gs = ctx.group_state?;
    for candidate in gs.assignments.rez_priority_order() {
        if candidate == 0 || candidate == ctx.bot_handle {
            continue;
        }
        if !ctx.interface.unit_is_alive(candidate) {
            return Some(candidate);
        }
    }
    None
}
