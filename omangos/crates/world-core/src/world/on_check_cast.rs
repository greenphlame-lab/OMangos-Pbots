//! `Spell::OnCheckCast(strict)`: the core's own per-spell arms of `CheckCast`'s last check, then
//! the spell's bound script. Every `CheckCast` pass asks it — the strict one a cast starts with,
//! and the non-strict one `Spell::cast` runs as the cast goes off.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::OnCheckCast` (:7914-7944), reached from
//! `Spell::CheckCast` (:6002)

use shared::ObjectGuid;

use super::{Entity, MapState};
use crate::spells::{CastFailure as Reason, SpellTemplate};

/// Capture Spirit: castable only at the spirits it captures. upstream: `case 7914`
const CAPTURE_SPIRIT: u32 = 7914;
/// The creature entries Capture Spirit may target. upstream: Spell.cpp (:7921-7923)
const CAPTURE_SPIRIT_TARGETS: [u32; 8] = [4663, 4664, 4665, 4666, 4667, 4668, 4705, 13_019];
/// Summon Screecher Spirit: one spirit per screecher corpse. upstream: `case 12699`
const SUMMON_SCREECHER_SPIRIT: u32 = 12_699;
/// The six Life Tap ranks `spell_life_tap` binds. upstream: vanilla `spell_scripts`
pub(super) const LIFE_TAP_RANKS: [u32; 6] = [1454, 1455, 1456, 11_687, 11_688, 11_689];

impl MapState {
    /// `Spell::OnCheckCast(strict)` for `caster`'s cast of `spell` at `target` (the caster itself
    /// for a cast that names no other unit); `None` lets the cast go on.
    ///
    /// * Capture Spirit (7914) refuses a unit target of any entry but its eight spirits — a guid's
    ///   entry, so a player (entry 0) is refused too.
    /// * Summon Screecher Spirit (12699) needs a creature no earlier cast of it has hit, and the
    ///   non-strict pass — the cast going off — marks the creature as hit
    ///   (`RegisterHitBySpell`), so a second spirit cannot be raised from it this life.
    /// * Life Tap: `SPELL_FAILED_FIZZLE` when its value exceeds the caster's health. Its other
    ///   half, pricing the health it spends, happens only on the non-strict pass, which a
    ///   triggered (instant) Life Tap never runs — see [`MapState::life_tap`].
    /// * any other spell asks its bound script.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::OnCheckCast` (:7914-7944, `case 7914` :7918-7925),
    /// classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp `LifeTap::OnCheckCast`
    pub(super) fn on_check_cast_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        target: ObjectGuid,
        strict: bool,
    ) -> Option<Reason> {
        if spell.id == CAPTURE_SPIRIT {
            // `if (ObjectGuid target = m_targets.getUnitTargetGuid())`: a cast naming no unit
            // (here, its caster) passes.
            return (target != caster
                && target.is_unit()
                && !CAPTURE_SPIRIT_TARGETS.contains(&target.entry()))
            .then_some(Reason::BAD_TARGETS);
        }
        if spell.id == SUMMON_SCREECHER_SPIRIT {
            // `m_targets.getUnitTarget()`: a creature, not yet hit by this spell.
            let creature =
                target != caster && matches!(self.sim.map.get(target), Some(Entity::Creature(_)));
            if !creature || self.creature_hit_by_spell(target, spell.id) {
                return Some(Reason::BAD_TARGETS);
            }
            if !strict {
                self.sim
                    .creature_spell_hits
                    .entry(target)
                    .or_default()
                    .insert(spell.id);
            }
            return None;
        }
        if LIFE_TAP_RANKS.contains(&spell.id) {
            // `if (spell->GetScriptValue() > int32(spell->GetCaster()->GetHealth())) return
            // SPELL_FAILED_FIZZLE;`
            let health = self.sim.map.get(caster).map_or(0, Entity::health);
            return (self.life_tap_base(caster, spell, 0) > health).then_some(Reason::FIZZLE);
        }
        let registry = self.sim.script_services.registry.clone();
        let script = registry.spell_script(spell.id)?;
        let ctx = super::ScriptCtx {
            task: self,
            me: target,
        };
        script
            .check_cast(&ctx, caster, strict)
            .err()
            .map(super::cast_denied_reason)
    }

    /// Whether `creature` has been hit by `spell` since it last stood up.
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::HasBeenHitBySpell` (:3086)
    pub(super) fn creature_hit_by_spell(&self, creature: ObjectGuid, spell: u32) -> bool {
        self.sim
            .creature_spell_hits
            .get(&creature)
            .is_some_and(|hits| hits.contains(&spell))
    }
}
