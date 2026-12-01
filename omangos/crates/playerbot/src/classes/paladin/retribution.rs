use crate::{Sel, Seq};
/// Retribution Paladin behavior tree (Classic / Vanilla).
///
/// Priority: emergency shield → self-heal → Hammer of Wrath → Exorcism →
///   Judgement (with seal) → maintain seal → Consecration
use crate::{
    data::spells::vanilla::paladin::{
        CONSECRATION, DIVINE_SHIELD, EXORCISM, FLASH_OF_LIGHT, HAMMER_OF_WRATH, HOLY_SHOCK,
        JUDGEMENT, SEAL_OF_COMMAND, SEAL_OF_RIGHTEOUSNESS,
    },
    engine::bt::{
        Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat},
        Op::Below,
        Resource::{SelfHealthPct, TargetHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

// Any seal the paladin can already have up. Seals are mutually exclusive, so *any* of them means
// "a seal is running" and the rotation must not burn a GCD re-sealing. All three chains are listed
// in full: `engine::bt::cast` down-ranks, so a levelling paladin is holding a low rank, and an
// omitted rank is a level band in which the bot re-seals every GCD.
pub(super) const SEAL_RANKS: &[SpellId] = &[
    // Seal of Righteousness ranks 1-8 (20154 and 21084 are both rank 1).
    SpellId(20154),
    SpellId(21084),
    SpellId(20287),
    SpellId(20288),
    SpellId(20289),
    SpellId(20290),
    SpellId(20291),
    SpellId(20292),
    SEAL_OF_RIGHTEOUSNESS,
    // Seal of Command ranks 1-5.
    SpellId(20375),
    SpellId(20915),
    SpellId(20918),
    SpellId(20919),
    SEAL_OF_COMMAND,
    // Seal of the Crusader ranks 1-6.
    SpellId(21082),
    SpellId(20162),
    SpellId(20305),
    SpellId(20306),
    SpellId(20307),
    SpellId(20308),
];

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (paladin-wide list).
        super::boost(),
        // Melee approach handled by the `position_close` behaviour.
        // Emergency bubble.
        Seq!(Cmp(SelfHealthPct, Below(20)), CastOnSelf(DIVINE_SHIELD)),
        // Self-heal on serious damage.
        Seq!(Cmp(SelfHealthPct, Below(40)), CastOnSelf(FLASH_OF_LIGHT)),
        Seq!(
            InCombat,
            Sel!(
                // Execute phase.
                Seq!(
                    Cmp(TargetHealthPct, Below(20)),
                    CastOnTarget(HAMMER_OF_WRATH)
                ),
                // Talented instants.
                CastOnTarget(HOLY_SHOCK),
                CastOnTarget(EXORCISM),
                // Judgement — only with a seal up.
                Seq!(
                    Bt::self_missing_any_rank(SEAL_RANKS).not(),
                    CastOnTarget(JUDGEMENT),
                ),
                // Re-seal.
                Seq!(
                    Bt::self_missing_any_rank(SEAL_RANKS),
                    Sel!(
                        CastOnSelf(SEAL_OF_COMMAND),
                        CastOnSelf(SEAL_OF_RIGHTEOUSNESS),
                    ),
                ),
                // AoE threat/damage.
                CastOnSelf(CONSECRATION),
            ),
        ),
    )
}
