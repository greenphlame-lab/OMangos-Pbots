use crate::{Sel, Seq};
/// Protection Paladin behavior tree (Classic / Vanilla).
///
/// No taunt in vanilla — threat from Righteous Fury + seal/judgement/consecration.
/// Priority: Righteous Fury → Divine Shield → Holy Shield → Consecration → Exorcism → Hammer of
///   Wrath → Judgement (with seal) → re-seal → Holy Wrath
use crate::{
    data::spells::vanilla::paladin::{
        CONSECRATION, DIVINE_SHIELD, EXORCISM, HAMMER_OF_WRATH, HOLY_WRATH, JUDGEMENT,
        SEAL_OF_COMMAND, SEAL_OF_RIGHTEOUSNESS,
    },
    engine::bt::{
        Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat},
        Op::Below,
        Resource::{SelfHealthPct, TargetHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

const HOLY_SHIELD: SpellId = SpellId(20928); // rank 3 talent (the vanilla cap)
const RIGHTEOUS_FURY: SpellId = SpellId(25780);

// Any seal the paladin can already have up. Seals are mutually exclusive, so *any* of them means
// "a seal is running" and the rotation must not burn a GCD re-sealing. All three chains are listed
// in full: `engine::bt::cast` down-ranks, so a levelling paladin is holding a low rank, and an
// omitted rank is a level band in which the bot re-seals every GCD.
const SEAL_RANKS: &[SpellId] = &[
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
        // Maintain Righteous Fury (100% bonus threat).
        Seq!(Bt::self_missing(RIGHTEOUS_FURY), CastOnSelf(RIGHTEOUS_FURY),),
        // Emergency bubble.
        Seq!(Cmp(SelfHealthPct, Below(15)), CastOnSelf(DIVINE_SHIELD)),
        // Melee approach handled by the `position_close` behaviour.
        Seq!(
            InCombat,
            Sel!(
                // Holy Shield mitigation + damage (upstream relevance HIGH+3).
                CastOnSelf(HOLY_SHIELD),
                // Consecration — the paladin's threat on every mob around it (upstream `aoe`
                // strategy: "melee light aoe" HIGH+2, "consecration" HIGH — both above the single-
                // target Exorcism / seal / Judgement at NORMAL).
                CastOnSelf(CONSECRATION),
                // Instant damage/threat.
                CastOnTarget(EXORCISM),
                // Execute phase.
                Seq!(
                    Cmp(TargetHealthPct, Below(20)),
                    CastOnTarget(HAMMER_OF_WRATH)
                ),
                // Judgement with seal.
                Seq!(
                    Bt::self_missing_any_rank(SEAL_RANKS).not(),
                    CastOnTarget(JUDGEMENT),
                ),
                // Re-seal.
                Seq!(
                    Bt::self_missing_any_rank(SEAL_RANKS),
                    CastOnSelf(SEAL_OF_RIGHTEOUSNESS),
                ),
                // Undead AoE.
                CastOnSelf(HOLY_WRATH),
            ),
        ),
    )
}
