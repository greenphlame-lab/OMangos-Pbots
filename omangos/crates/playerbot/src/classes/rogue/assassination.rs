use crate::{Sel, Seq};
/// Assassination Rogue behavior tree (Classic / Vanilla).
///
/// Priority: Vanish (emergency) → Kick interrupt → Slice and Dice upkeep →
///   Backstab → Hemorrhage → Eviscerate → Rupture → Sinister Strike
use crate::{
    data::spells::vanilla::rogue::{
        BACKSTAB, EVISCERATE, HEMORRHAGE, KICK, RUPTURE, SINISTER_STRIKE, SLICE_AND_DICE, VANISH,
    },
    engine::aura_helpers::{RUPTURE_RANKS, SLICE_AND_DICE_RANKS},
    engine::bt::{
        Bt::{
            self, ApplyPoisons, CastOnSelf, CastOnTarget, Cmp, InCombat, IsBehindTarget,
            KnowsSpell, MainHandIs, TargetIsCasting,
        },
        Op::{Above, Below},
        Resource::{SelfComboPoints, SelfEnergy, SelfHealthPct, TargetHealthPct},
        WeaponType,
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::World;

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World => world_tree(),
        ActiveFsm::Dead => Bt::Noop,
    }
}

fn world_tree<W: World + 'static>() -> Bt<W> {
    // Keep weapon poisons applied while out of combat.
    Bt::throttle(30_000, ApplyPoisons)
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (rogue-wide list).
        super::boost(),
        // Melee approach handled by the `position_close` behaviour.
        // DEFENSIVE: "Oh Crap" Logic
        Seq!(Cmp(SelfHealthPct, Below(15)), CastOnSelf(VANISH)),
        // 3. MAIN COMBAT LOOP
        Seq!(
            InCombat,
            Sel!(
                // INTERRUPTS: Don't check energy, just Kick if they cast.
                Seq!(TargetIsCasting, CastOnTarget(KICK)),
                // MAINTENANCE: Slice and Dice is a ~40% DPS increase.
                // We check this before finishers to ensure 100% uptime.
                Seq!(
                    Cmp(SelfComboPoints, Above(0)),
                    Bt::self_missing_any_rank(SLICE_AND_DICE_RANKS),
                    CastOnSelf(SLICE_AND_DICE),
                ),
                // 4. FINISHERS (The Big Damage)
                // Pro Tip: We only finish at 4+ CP to maximize Energy-to-Damage ratio.
                Seq!(
                    Cmp(SelfComboPoints, Above(3)),
                    Sel!(
                        // Rupture: Keep this DoT up on the target.
                        Seq!(
                            Bt::target_missing_any_rank(RUPTURE_RANKS),
                            CastOnTarget(RUPTURE)
                        ),
                        // Eviscerate: The default CP dump.
                        CastOnTarget(EVISCERATE),
                    ),
                ),
                // 5. GENERATORS (The "Rhythm" Logic)
                // Pro Tip: "Pooling" — Don't spam builders if energy is low
                // unless we are about to cap (100 energy).
                Seq!(
                    Sel!(Cmp(SelfEnergy, Above(59)), Cmp(TargetHealthPct, Below(35)),),
                    Sel!(
                        // Backstab: The priority builder (requires Dagger + Behind).
                        Seq!(
                            MainHandIs(WeaponType::Dagger),
                            IsBehindTarget,
                            CastOnTarget(BACKSTAB),
                        ),
                        // Hemorrhage: Efficient builder if talented (Subtlety).
                        // Gated on KnowsSpell so Assa/Combat rogues without
                        // the talent fall through to Sinister Strike.
                        Seq!(KnowsSpell(HEMORRHAGE), CastOnTarget(HEMORRHAGE)),
                        // Sinister Strike: The "I have nothing else" fallback.
                        CastOnTarget(SINISTER_STRIKE),
                    ),
                ),
            ),
        ),
    )
}
