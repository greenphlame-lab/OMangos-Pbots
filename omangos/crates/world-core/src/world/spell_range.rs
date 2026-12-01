//! `Spell::GetMinMaxRange` — the band a cast has to land inside, and the four separate things that
//! decide it.
//!
//! The function reads like a sum of a DBC row and some padding, and that reading is wrong in the
//! one case that matters most. The reference:
//!
//! ```text
//! if (spellRange->Flags & SPELL_RANGE_FLAG_MELEE)
//! {
//!     if (caster)
//!         rangeMod = caster->GetCombinedCombatReach(target ? target : caster, true, 0.f);
//! }
//! else
//! {
//!     …
//!     minRange = GetSpellMinRange(spellRange) + meleeRange;
//!     maxRange = GetSpellMaxRange(spellRange);
//!     …
//! }
//! …
//! maxRange += rangeMod;
//! ```
//!
//! **The melee arm never reads the row's distances.** `minRange` and `maxRange` are still the
//! zeroes they were initialised to when that arm finishes, so the whole of a melee spell's range is
//! `rangeMod`, and `rangeMod` is `GetCombinedCombatReach` — `max(ATTACK_DISTANCE, casterReach +
//! targetReach + BASE_MELEERANGE_OFFSET)`, i.e. `max(5.0, a + b + 1.33)`. The 5.0 sitting in
//! `SpellRange.dbc` row 2 is *discarded*; the 5.0 that ends up being used is `ATTACK_DISTANCE`, a
//! different constant that merely happens to share the value. Reading the row and then padding it
//! with the reaches — `5.0 + a + b` — gives 8.0 between two players where the reference gives 5.0,
//! and it grows with the target: 15.5 against a 9.0-reach boss where the reference gives 11.83.
//! That is the whole difference between "melee range" and "melee range plus half again".
//!
//! **1,075 of the 22,374 1.12 spells** sit on that row — `SpellRange.dbc` index 2, "Combat Range",
//! the one row of 28 that carries any `Flags` at all. Its sibling `SPELL_RANGE_FLAG_RANGED` (`0x2`)
//! is set on no row, which collapses two branches of the else arm: `meleeRange` is always `0`, and
//! the `!(Flags & SPELL_RANGE_FLAG_RANGED)` guard on the minimum is always true. Both are ported
//! here as that absence rather than as branches — see [`MapState::spell_min_max_range`].
//!
//! **The minimum takes the reaches too.** `minRange += rangeMod` widens the dead zone of the 153
//! spells on a min-range row (index 74 "Ranged Weapon" 8..30, 94 "Sting" 8..40, 95 "Charge" 8..25,
//! 114 "Hunter Range" 8..35, 54 "Geoff Monster Shoot" 5..30, and the three 10-yard rows), so a
//! hunter cannot start a Sting from inside the reaches either. Note that the leeway added *after*
//! it is not part of it: `rangeMod` gains [`MELEE_LEEWAY`](super::melee_leeway) on the line below,
//! and only `maxRange` is summed with `rangeMod` again at the end. A min-range spell does not
//! become harder to be too close to because both parties are running.
//!
//! **A next-swing ability has no range at all.** `IsNextMeleeSwingSpell` short-circuits the whole
//! function to `{0, 100}` before the row is even looked up. Heroic Strike, Cleave, Maul and the
//! other 277 are *queued* onto the next auto-attack rather than delivered, so rejecting the queue
//! request for distance would be rejecting the wrong thing — the swing itself is gated later by
//! `Unit::CanReachWithMeleeAttack`. 279 of the 280 sit on range index 2, so this arm and the melee
//! arm above answer for the same spells and the short circuit wins.
//!
//! **What is deliberately absent.** Three arms of the reference are not here, each for a stated
//! reason rather than an oversight:
//!
//! * **`RangedModRange`** (`maxRange *= ranged->GetProto()->RangedModRange * 0.01f`) is **dead in
//!   1.12 data**. `Player::GetWeaponForAttack` returns `nullptr` for anything whose `Class !=
//!   ITEM_CLASS_WEAPON`, and *every* `item_template` row that is both a weapon and ranged-slot and
//!   obtainable carries `rangedmodrange = 100` — an exact `× 1.0`. The only other values in the
//!   whole table are 22 `Monster - …` display bows/guns/wands at `0` (no vendor, loot or quest
//!   grants one, and the multiply is gated on `TYPEID_PLAYER` besides) and 8 fishing poles at `3`,
//!   which never reach it because no `Fishing` row carries `SPELL_ATTR_USES_RANGED_SLOT`.
//! * **The `strict` parameter and `CheckRange`'s non-strict tolerance** (`maxRange += min(3.f,
//!   maxRange * 0.1f)` when the row is unflagged and `!strict`). This port re-checks nothing at
//!   cast completion — `cast_state::finish_casts` goes straight to `execute_cast` — so there is no
//!   non-strict call site to serve, and every arm below is the `strict == true` instantiation. A
//!   `strict` argument that only ever receives `true` is a placeholder, so there isn't one.
//! * **The corpse target** in `if (target || m_targets.getCorpseTarget())`. This port routes
//!   resurrection through its own handler and never builds a corpse-targeted `Spell`, so the
//!   disjunct has no second arm to take.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6157-6213) over
//! classic/src/game/Entities/Object.cpp `WorldObject::GetCombinedCombatReach` (:1729-1747)

use shared::ObjectGuid;

use super::{MapState, melee_leeway, spell_mod_base};
use crate::spells::{self, SpellTemplate};

/// The maximum a next-swing ability is handed instead of a range check. Not a distance anyone
/// measures — it is large enough that `CheckRange` cannot reject the queue request, and the swing
/// it queues is gated by `Unit::CanReachWithMeleeAttack` when it lands.
/// upstream: the `return { 0.0f, 100.0f }` of `Spell::GetMinMaxRange` (:6161)
const NEXT_MELEE_SWING_MAX_RANGE: f32 = 100.0;

impl MapState {
    /// The `(minimum, maximum)` distance band `spell` may be cast across, from `caster` at
    /// `target` — `None` for a cast with no unit target.
    ///
    /// This is `Spell::GetMinMaxRange` transcribed, and the transcription is the point: the four
    /// terms interleave in an order that is not recoverable from the answer. `minRange` is finished
    /// before the leeway is added and never sees it; `SPELLMOD_RANGE` lands on the raw DBC maximum
    /// before the combat reaches are folded in; and the melee arm never reads the DBC at all. See
    /// the [module documentation](self) for what each arm is worth in 1.12 data, and for the three
    /// arms this port deliberately omits.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6157-6213)
    pub(crate) fn spell_min_max_range(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        target: Option<ObjectGuid>,
    ) -> (f32, f32) {
        // `if (strict && IsNextMeleeSwingSpell(m_spellInfo)) return { 0.0f, 100.0f };` — this port
        // only ever runs the strict instantiation (see the module note), so the guard is
        // unconditional here.
        if spells::is_next_melee_swing(spell) {
            return (0.0, NEXT_MELEE_SWING_MAX_RANGE);
        }
        let mut min_range = 0.0_f32;
        let mut max_range = 0.0_f32;
        let mut range_mod = 0.0_f32;
        // `if (spellRange)` — a spell whose `rangeIndex` names no row keeps all three zeroes, so it
        // reaches exactly nothing. No 1.12 spell does; an empty test store does.
        let melee_row = self.sim.dbc.spell_range_is_melee(spell.range_index);
        if self.sim.dbc.spell_range_exists(spell.range_index) {
            if melee_row {
                // The row's 0..5 is not read. The whole band is the combined melee reach, floored
                // at `ATTACK_DISTANCE`, of the caster against the target — or against itself when
                // there is no target (`target ? target : caster`).
                range_mod = self.combined_melee_reach(caster, target.unwrap_or(caster));
            } else {
                // `meleeRange` is the `SPELL_RANGE_FLAG_RANGED` term, and no 1.12 row carries that
                // flag, so it is a constant zero and `minRange` starts at the row's own minimum.
                min_range = self.sim.dbc.spell_range_min(spell.range_index);
                max_range = self.sim.dbc.spell_range_max(spell.range_index);
                if let Some(target) = target {
                    range_mod = self.combat_reach(caster) + self.combat_reach(target);
                    // …and with `SPELL_RANGE_FLAG_RANGED` dead, the guard on this is just
                    // `minRange > 0.0f`. The dead zone widens with the two hitboxes exactly as the
                    // maximum does.
                    if min_range > 0.0 {
                        min_range += range_mod;
                    }
                }
            }
            // The latency allowance two units in forward motion get, on `rangeMod` and therefore on
            // the MAXIMUM only — `minRange` is already final. Its gate is not the melee swing's:
            // forward motion rather than any motion, and a melee row OR a player target. See
            // [`melee_leeway`](super::melee_leeway).
            if let Some(target) = target {
                range_mod += melee_leeway::spell_range_melee_leeway(
                    melee_leeway::Motion::forward_not_walking(
                        self.unit_moving_forward_not_walking(caster),
                    ),
                    melee_leeway::Motion::forward_not_walking(
                        self.unit_moving_forward_not_walking(target),
                    ),
                    melee_row,
                    target.is_player(),
                );
            }
        }
        // `modOwner->ApplySpellMod(SPELLMOD_RANGE, maxRange)` — on the bare DBC maximum, before the
        // reaches. A pet or totem inherits its commander's talents, hence `controlling_player`
        // rather than the raw caster, matching `GetSpellModOwner`. Note it is a no-op on the melee
        // arm's percentage talents, whose `maxRange` is still zero here — which is upstream's
        // behaviour and not an accident of ordering.
        max_range = self.modded_range(self.controlling_player(caster), spell, max_range);
        (min_range, max_range + range_mod)
    }

    /// [`Self::apply_spell_mods`] for a float range, the sibling of
    /// [`Self::modded_radius`](Self::modded_radius).
    ///
    /// Float rather than integer for the same reason the radius is: 8 of the 25 live
    /// `SPELLMOD_RANGE` talents are flat (`AURA_ADD_FLAT_MODIFIER`) — Hawk Eye's +2/+4/+6 yards,
    /// Flame Throwing, Improved Lightning Bolt, Improved Smite — and routing them through the
    /// coefficient (hundredths) path would divide them by 100 on the way in.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::ApplySpellMod` instantiated at
    /// `float` (:2577), called from classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange`
    /// (:6208)
    pub(super) fn modded_range(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        range: f32,
    ) -> f32 {
        let (flat, pct) =
            self.spell_mod_terms(caster, spell, spells::SPELLMOD_RANGE, spell_mod_base(range));
        #[expect(
            clippy::cast_precision_loss,
            reason = "spellmod terms are small integers; upstream folds them into a float range"
        )]
        let widened = (range + flat as f32) * pct.max(0) as f32 / 100.0;
        widened
    }
}

#[cfg(test)]
mod tests {
    use crate::auras;
    use crate::spells::{self, SpellTemplate};
    use crate::world::aura_state;
    use crate::world::cast_state;
    use crate::world::harness::TestMap;

    /// `SpellRange.dbc` index 2, "Combat Range" — 0..5 yd, `Flags = SPELL_RANGE_FLAG_MELEE`, the
    /// one flagged row of the 28, referenced by 1,075 of the 22,374 1.12 spells.
    const COMBAT_RANGE: u32 = 2;
    const SPELL_RANGE_FLAG_MELEE: i32 = 0x1;
    /// `SpellRange.dbc` index 114, "Hunter Range" — 8..35 yd, the widest-used min-range row
    /// (58 spells, Auto Shot among them).
    const HUNTER_RANGE: u32 = 114;
    /// `SpellRange.dbc` index 4, "Medium Range" — 0..30 yd, the busiest unflagged row (1,598
    /// spells).
    const MEDIUM_RANGE: u32 = 4;
    /// An index that names no row in the 28-row table, and that no 1.12 spell carries.
    const NO_SUCH_ROW: u32 = 7_000;

    /// A player's `UNIT_FIELD_COMBATREACH`, and the harness creature's — the median of the 10,534
    /// `creature_model_info` rows is the same 1.5.
    const REACH: f32 = 1.5;
    /// upstream: classic/src/game/Entities/Unit.h `BASE_MELEERANGE_OFFSET` (:65).
    const BASE_MELEERANGE_OFFSET: f32 = 1.33;
    /// upstream: classic/src/game/Entities/ObjectDefines.h `ATTACK_DISTANCE` (:26).
    const ATTACK_DISTANCE: f32 = 5.0;
    /// upstream: classic/src/game/Entities/ObjectDefines.h `MELEE_LEEWAY` (:27).
    const MELEE_LEEWAY: f32 = 8.0 / 3.0;
    /// `MOVEFLAG_FORWARD`, as a client writes it.
    const MOVEFLAG_FORWARD: u32 = 0x0000_0001;

    /// A template on `range_index`, with nothing else set.
    fn ranged_spell(id: u32, range_index: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.range_index = range_index;
        spell
    }

    /// Asserts a `(min, max)` band to within a float hair, naming both numbers on failure. The
    /// bands here are exact reference arithmetic, not approximations, so the tolerance is only
    /// there to survive `f32` addition order.
    #[track_caller]
    fn assert_band(got: (f32, f32), want: (f32, f32), what: &str) {
        assert!(
            (got.0 - want.0).abs() < 1e-4 && (got.1 - want.1).abs() < 1e-4,
            "{what}: expected {want:?}, got {got:?}"
        );
    }

    /// **The melee arm never reads the row.** A `SPELL_RANGE_FLAG_MELEE` spell's whole band is
    /// `GetCombinedCombatReach`, and the 5.0 in `SpellRange.dbc` row 2 is discarded — the 5.0 that
    /// survives is `ATTACK_DISTANCE`, a different constant of coincidentally equal value.
    ///
    /// The two arithmetics part company by a lot. Adding the reaches to the row (`5.0 + a + b`)
    /// reaches 8.0 between two players where the reference reaches 5.0, and 15.5 against a
    /// 9.0-reach target where the reference reaches 11.83 — the same `min(a + b, 3.67)` yards of
    /// over-reach on every one of the 1,075 spells that sit on this row, which is to say on every
    /// melee ability in the game. So the failing halves here are as much the point as the passing
    /// ones.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6170-6174) over
    /// classic/src/game/Entities/Object.cpp `WorldObject::GetCombinedCombatReach` (:1734-1747)
    #[tokio::test]
    async fn a_melee_row_reaches_its_combined_combat_reach_and_not_the_dbc_distance() {
        const STRIKE: u32 = 1_752; // Sinister Strike
        /// A tauren-sized target: 1.5 + 9.0 + 1.33 clears the floor outright.
        const BIG_REACH: f32 = 9.0;

        let strike = ranged_spell(STRIKE, COMBAT_RANGE);
        let mut fixture = TestMap::new()
            .with_spells([strike.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_range_flagged(COMBAT_RANGE, 0.0, 5.0, SPELL_RANGE_FLAG_MELEE);
            });
        let caster = fixture.spawn_player(|_| {});
        let peer = fixture.spawn_player(|_| {});
        let big = fixture.spawn_creature(|creature| creature.combat_reach = BIG_REACH);
        let map = fixture.map();

        // 1.5 + 1.5 + 1.33 = 4.33, under the floor, so the band is ATTACK_DISTANCE exactly.
        assert_band(
            map.spell_min_max_range(caster, &strike, Some(peer)),
            (0.0, ATTACK_DISTANCE),
            "two players on a melee row reach ATTACK_DISTANCE, NOT the row's 5.0 plus 3.0 of reach",
        );
        // …and above the floor it is the sum, still without the row's 5.0 anywhere in it.
        assert_band(
            map.spell_min_max_range(caster, &strike, Some(big)),
            (0.0, REACH + BIG_REACH + BASE_MELEERANGE_OFFSET),
            "a 9.0-reach target: 11.83, NOT the 15.5 that adding the row would give",
        );
        // `target ? target : caster` — with no unit target the caster is measured against itself.
        assert_band(
            map.spell_min_max_range(caster, &strike, None),
            (0.0, ATTACK_DISTANCE),
            "no unit target: the caster is its own victim in GetCombinedCombatReach",
        );
    }

    /// The unflagged arm, which DOES read the row — and pads **both** ends of it with the combat
    /// reaches. `minRange += rangeMod` was the unported half: it widens the dead zone of the 153
    /// spells on a min-range row, so a hunter's Sting is refused from inside the two hitboxes and
    /// not merely from inside a bare 8 yards.
    ///
    /// The `if (minRange > 0.0f)` guard is why the 0..30 row's minimum stays at zero rather than
    /// becoming 3.0 — a wand at point blank has no dead zone, and giving it one would have been the
    /// easy way to get this wrong.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6183-6193)
    #[tokio::test]
    async fn an_unflagged_rows_minimum_and_maximum_both_take_the_combat_reaches() {
        const STING: u32 = 3_043;
        const WAND: u32 = 5_019;

        let sting = ranged_spell(STING, HUNTER_RANGE);
        let wand = ranged_spell(WAND, MEDIUM_RANGE);
        let mut fixture = TestMap::new()
            .with_spells([sting.clone(), wand.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_range(HUNTER_RANGE, 8.0, 35.0);
                dbc.push_spell_range(MEDIUM_RANGE, 0.0, 30.0);
            });
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let map = fixture.map();

        assert_band(
            map.spell_min_max_range(caster, &sting, Some(victim)),
            (8.0 + REACH * 2.0, 35.0 + REACH * 2.0),
            "8..35 widened at BOTH ends by the two reaches",
        );
        assert_band(
            map.spell_min_max_range(caster, &wand, Some(victim)),
            (0.0, 30.0 + REACH * 2.0),
            "a zero minimum stays zero: `if (minRange > 0.0f)` guards the widening",
        );
        // `if (target || m_targets.getCorpseTarget())` — no target, no rangeMod at either end.
        assert_band(
            map.spell_min_max_range(caster, &sting, None),
            (8.0, 35.0),
            "with no unit target the band is the bare row",
        );
    }

    /// `MELEE_LEEWAY` joins `rangeMod` on the line AFTER the minimum has been finished, and only
    /// `maxRange` is summed with `rangeMod` again. So two units running at each other widen the far
    /// end of a Sting's band and leave its dead zone exactly where it was — being too close does
    /// not get easier to forgive because everyone is moving.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6196-6198, after
    /// :6191's `minRange += rangeMod`)
    #[tokio::test]
    async fn the_leeway_lands_on_the_maximum_and_never_on_the_minimum() {
        const STING: u32 = 3_043;
        const STRIKE: u32 = 1_752;

        let sting = ranged_spell(STING, HUNTER_RANGE);
        let strike = ranged_spell(STRIKE, COMBAT_RANGE);
        let mut fixture = TestMap::new()
            .with_spells([sting.clone(), strike.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_range(HUNTER_RANGE, 8.0, 35.0);
                dbc.push_spell_range_flagged(COMBAT_RANGE, 0.0, 5.0, SPELL_RANGE_FLAG_MELEE);
            });
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_player(|_| {});
        for who in [caster, victim] {
            fixture.map().sim.movement_info.insert(
                who,
                wire::MovementInfo {
                    flags: MOVEFLAG_FORWARD,
                    ..wire::MovementInfo::default()
                },
            );
        }
        let map = fixture.map();

        assert_band(
            map.spell_min_max_range(caster, &sting, Some(victim)),
            (8.0 + REACH * 2.0, 35.0 + REACH * 2.0 + MELEE_LEEWAY),
            "both running forward at a player: the MAXIMUM gains the leeway, the minimum does not",
        );
        assert_band(
            map.spell_min_max_range(caster, &strike, Some(victim)),
            (0.0, ATTACK_DISTANCE + MELEE_LEEWAY),
            "and on a melee row the leeway sits on top of the combined reach, not on the row",
        );
    }

    /// A next-swing ability is *queued* onto the auto-attack rather than delivered, so
    /// `GetMinMaxRange` short-circuits to a flat `{0, 100}` before the row is ever looked up. The
    /// swing it queues is gated later, by `Unit::CanReachWithMeleeAttack`.
    ///
    /// 279 of the 280 next-swing rows in 1.12 sit on `SpellRange.dbc` index 2, so this arm and the
    /// melee arm answer for the same spells — which makes the short circuit's precedence the whole
    /// of its observable behaviour, and the same spell with the attribute cleared the only honest
    /// control for it.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6160-6161) over
    /// classic/src/game/Spells/SpellMgr.h `IsNextMeleeSwingSpell` (:182-185)
    #[tokio::test]
    async fn a_next_swing_ability_has_no_range_band_at_all() {
        /// Heroic Strike rank 1 — `attributes & SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE`.
        const HEROIC_STRIKE: u32 = 78;
        /// Maul rank 1 — the other bit, `SPELL_ATTR_ON_NEXT_SWING`.
        const MAUL: u32 = 6_807;
        const SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE: u32 = 0x0000_0004;
        const SPELL_ATTR_ON_NEXT_SWING: u32 = 0x0000_0400;

        let mut heroic = ranged_spell(HEROIC_STRIKE, COMBAT_RANGE);
        heroic.attributes |= SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE;
        let mut maul = ranged_spell(MAUL, COMBAT_RANGE);
        maul.attributes |= SPELL_ATTR_ON_NEXT_SWING;
        let plain = ranged_spell(HEROIC_STRIKE, COMBAT_RANGE);
        let mut fixture = TestMap::new()
            .with_spells([heroic.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_range_flagged(COMBAT_RANGE, 0.0, 5.0, SPELL_RANGE_FLAG_MELEE);
            });
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let map = fixture.map();

        assert_band(
            map.spell_min_max_range(caster, &heroic, Some(victim)),
            (0.0, 100.0),
            "SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE: queued, so never rejected for distance",
        );
        assert_band(
            map.spell_min_max_range(caster, &maul, Some(victim)),
            (0.0, 100.0),
            "the second attribute bit is the same predicate",
        );
        assert_band(
            map.spell_min_max_range(caster, &plain, Some(victim)),
            (0.0, ATTACK_DISTANCE),
            "CONTROL: the identical melee row without the attribute is back to its combined reach",
        );
    }

    /// `SPELLMOD_RANGE` lands on the raw DBC maximum, BEFORE the combat reaches are folded in —
    /// `(30 × 1.2) + 3.0 = 39.0`, not `(30 + 3.0) × 1.2 = 39.6`. Applying it after would over-scale
    /// every one of the 25 live range talents by the two hitboxes, and the two orderings differ by
    /// exactly the reaches times the percentage.
    ///
    /// It never touches the minimum, and it never touches a melee row (whose `maxRange` is still
    /// zero when the modifier is applied) — both of which are upstream's behaviour and neither of
    /// which is obvious from the answer.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6207-6208) over
    /// classic/src/game/Entities/Player.h `Player::ApplySpellMod` (:2577-2632)
    #[tokio::test]
    async fn a_range_talent_widens_the_dbc_maximum_before_the_reaches_are_added() {
        /// Frostbolt rank 1.
        const FROSTBOLT: u32 = 116;
        /// Arctic Reach rank 2 — `AURA_ADD_PCT_MODIFIER` on `SPELLMOD_RANGE`, +20%.
        const ARCTIC_REACH: u32 = 16_758;
        /// `SPELL_FAMILY_MAGE`.
        const FAMILY_MAGE: u32 = 3;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const EFFECT_APPLY_AURA: i32 = 6;
        /// `SPELL_ATTR_PASSIVE` — the talent applies without being cast.
        const SPELL_ATTR_PASSIVE: u32 = 0x40;
        /// Frostbolt's `spellfamilyflags`, and Arctic Reach's `effectitemtype1` affect mask over
        /// it — both read straight out of `vanilla.spell_template`.
        const FROSTBOLT_FAMILY_FLAGS: u64 = 1_075_314_720;
        const ARCTIC_REACH_AFFECT_MASK: u32 = 160;

        let mut frostbolt = ranged_spell(FROSTBOLT, MEDIUM_RANGE);
        frostbolt.family_name = FAMILY_MAGE;
        frostbolt.family_flags = FROSTBOLT_FAMILY_FLAGS;
        let mut melee = ranged_spell(FROSTBOLT, COMBAT_RANGE);
        melee.family_name = FAMILY_MAGE;
        melee.family_flags = FROSTBOLT_FAMILY_FLAGS;

        let mut talent = SpellTemplate::test_zeroed();
        talent.id = ARCTIC_REACH;
        talent.effect = [EFFECT_APPLY_AURA, 0, 0];
        talent.family_name = FAMILY_MAGE;
        talent.apply_aura = [auras::AURA_ADD_PCT_MODIFIER, 0, 0];
        talent.misc_value = [i32::try_from(spells::SPELLMOD_RANGE).expect("fits"), 0, 0];
        // +20%, as the row itself carries it: `effectbasepoints1` 19 over a `1..=1` die.
        talent.base_points = [19, 0, 0];
        talent.base_dice = [1, 0, 0];
        talent.die_sides = [1, 0, 0];
        talent.item_type = [ARCTIC_REACH_AFFECT_MASK, 0, 0];
        talent.attributes |= SPELL_ATTR_PASSIVE;

        let mut fixture = TestMap::new()
            .with_spells([frostbolt.clone(), talent.clone()])
            .with_dbc(|dbc| {
                dbc.push_spell_range(MEDIUM_RANGE, 0.0, 30.0);
                dbc.push_spell_range_flagged(COMBAT_RANGE, 0.0, 5.0, SPELL_RANGE_FLAG_MELEE);
            });
        let mage = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Control — without the talent, the plain 30 + reaches.
        assert_band(
            fixture
                .map()
                .spell_min_max_range(mage, &frostbolt, Some(victim)),
            (0.0, 30.0 + REACH * 2.0),
            "CONTROL: no talent, no widening",
        );

        aura_state::apply_spell_auras(fixture.map(), mage, mage, &talent, 0, spells::ALL_EFFECTS);

        assert_band(
            fixture
                .map()
                .spell_min_max_range(mage, &frostbolt, Some(victim)),
            (0.0, 30.0 * 1.2 + REACH * 2.0),
            "Arctic Reach scales the ROW's 30 to 36 and the reaches are added after",
        );
        assert_band(
            fixture
                .map()
                .spell_min_max_range(mage, &melee, Some(victim)),
            (0.0, ATTACK_DISTANCE),
            "a percentage talent finds a melee row's maxRange still zero and changes nothing",
        );
    }

    /// `if (spellRange)` — a `rangeIndex` naming no `SpellRange.dbc` row keeps all three of
    /// `minRange`, `maxRange` and `rangeMod` at zero, so the cast reaches nothing at all rather
    /// than its combat reaches.
    ///
    /// Every one of the 22,374 rows in 1.12 `spell_template` names one of the table's 28 indices,
    /// so this is unreachable in production and reachable only from a fixture that never seeded the
    /// row — which is exactly why it is worth pinning: it is the arm a test can silently fall into.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6166-6199)
    #[tokio::test]
    async fn a_spell_whose_range_index_names_no_row_reaches_nothing() {
        let orphan = ranged_spell(1, NO_SUCH_ROW);
        let mut fixture = TestMap::new().with_spells([orphan.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let map = fixture.map();

        assert_band(
            map.spell_min_max_range(caster, &orphan, Some(victim)),
            (0.0, 0.0),
            "no row: not even the combat reaches",
        );
    }

    /// The whole of it driven through the real `begin_cast`, at the geometry a player actually
    /// meets: a melee ability against a stationary target reaches 4.9 yards and not 5.1.
    ///
    /// Before this port read `GetCombinedCombatReach`, the same cast reached **8.0** — the DBC
    /// row's 5.0 plus both reaches — so a rogue could open from three yards outside the range the
    /// client draws, on all 1,075 spells that sit on this row. The 5.1 assertion is that regression
    /// test; the 4.9 one is the guard against over-correcting into a range nobody can hit from.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6216-6250) over
    /// `Spell::GetMinMaxRange` (:6157-6213)
    #[tokio::test]
    async fn a_melee_cast_reaches_five_yards_between_two_average_units_and_no_further() {
        const STRIKE: u32 = 1_752; // Sinister Strike — offensive, single target, melee row.

        let cast_at = |gap: f32| async move {
            let mut strike = ranged_spell(STRIKE, COMBAT_RANGE);
            strike.effect = [2, 0, 0]; // SPELL_EFFECT_SCHOOL_DAMAGE
            let mut fixture = TestMap::new().with_spells([strike]).with_dbc(|dbc| {
                dbc.push_spell_range_flagged(COMBAT_RANGE, 0.0, 5.0, SPELL_RANGE_FLAG_MELEE);
            });
            let caster = fixture.spawn_player(|player| player.spells.push(STRIKE));
            let victim = fixture.spawn_creature(|creature| creature.position.x = gap);
            cast_state::begin_cast(
                fixture.map(),
                caster,
                STRIKE,
                Some(victim),
                None,
                None,
                None,
            )
        };

        assert!(
            cast_at(4.9).await,
            "just inside ATTACK_DISTANCE: the ability connects"
        );
        assert!(
            !cast_at(5.1).await,
            "just outside it: SPELL_FAILED_OUT_OF_RANGE — the DBC row's 5.0 is NOT padded by the \
             two combat reaches, which would have let this land out to 8.0"
        );
    }

    /// A FRIENDLY cast is range-checked too. The oracle's guard is `if (target && target !=
    /// m_trueCaster)` — offensiveness has nothing to do with it — so a heal aimed past the band is
    /// `SPELL_FAILED_OUT_OF_RANGE` exactly as a Shadow Bolt is, and only a self-cast is exempt.
    ///
    /// This port used to gate the whole range block on the same `offensive` flag that guards the
    /// target-alive and line-of-sight checks, which meant every heal, buff and resurrect in the
    /// game was castable at any distance whatsoever. The two questions are separate: those other
    /// two gates live at a different oracle site with their own exemptions, and only the range one
    /// belongs to every non-triggered cast.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6240), reached from
    /// `Spell::CheckCast` (:5145) for every cast that is neither `m_IsTriggeredSpell` nor
    /// `m_triggeredByAuraSpell`
    #[tokio::test]
    async fn a_friendly_cast_is_range_checked_exactly_as_a_hostile_one_is() {
        /// Lesser Heal rank 1 — `SPELL_EFFECT_HEAL`, and so not `is_offensive`.
        const LESSER_HEAL: u32 = 2_050;
        /// `SPELL_EFFECT_HEAL`.
        const EFFECT_HEAL: i32 = 10;

        let heal_at = |gap: f32| async move {
            let mut heal = ranged_spell(LESSER_HEAL, MEDIUM_RANGE);
            heal.effect = [EFFECT_HEAL, 0, 0];
            let mut fixture = TestMap::new()
                .with_spells([heal])
                .with_dbc(|dbc| dbc.push_spell_range(MEDIUM_RANGE, 0.0, 30.0));
            let priest = fixture.spawn_player(|player| player.spells.push(LESSER_HEAL));
            let patient = fixture.spawn_player(|player| player.position.x = gap);
            cast_state::begin_cast(
                fixture.map(),
                priest,
                LESSER_HEAL,
                Some(patient),
                None,
                None,
                None,
            )
        };

        // 30.0 plus the two 1.5 reaches: the band ends at 33.0.
        assert!(heal_at(32.0).await, "inside 30 + reaches: the heal lands");
        assert!(
            !heal_at(34.0).await,
            "outside it: a heal is SPELL_FAILED_OUT_OF_RANGE like anything else, which a gate \
             keyed on `is_offensive` could never say"
        );
    }

    /// The range is measured in 3D: a patient 20 yards away on the ground but 30 yards up a cliff
    /// is 36 yards off, past the 33-yard band, even though the flat distance is well inside it.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6241,
    /// `GetDistance(target, true, DIST_CALC_NONE)` — the `is3D` argument)
    #[tokio::test]
    async fn the_cast_range_is_measured_in_three_dimensions() {
        /// Lesser Heal rank 1.
        const LESSER_HEAL: u32 = 2_050;
        /// `SPELL_EFFECT_HEAL`.
        const EFFECT_HEAL: i32 = 10;
        let heal_at = |height: f32| async move {
            let mut heal = ranged_spell(LESSER_HEAL, MEDIUM_RANGE);
            heal.effect = [EFFECT_HEAL, 0, 0];
            let mut fixture = TestMap::new()
                .with_spells([heal])
                .with_dbc(|dbc| dbc.push_spell_range(MEDIUM_RANGE, 0.0, 30.0));
            let priest = fixture.spawn_player(|player| player.spells.push(LESSER_HEAL));
            let patient = fixture.spawn_player(|player| {
                player.position.x = 20.0;
                player.position.z = height;
            });
            cast_state::begin_cast(
                fixture.map(),
                priest,
                LESSER_HEAL,
                Some(patient),
                None,
                None,
                None,
            )
        };

        assert!(heal_at(0.0).await, "20 yards on the flat: in range");
        assert!(
            !heal_at(30.0).await,
            "20 across and 30 up is 36 yards: SPELL_FAILED_OUT_OF_RANGE"
        );
    }
}
