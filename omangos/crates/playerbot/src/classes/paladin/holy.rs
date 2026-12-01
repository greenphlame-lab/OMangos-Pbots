use crate::{Sel, Seq};
/// Holy Paladin behavior tree (Classic / Vanilla).
///
/// Priority: Lay on Hands (critical) → Divine Shield self → critical heals →
///   medium heals → light heals → maintain blessing → damage (`offdps`: seal, judgement, and the
///   melee swing the engage starts for a holy paladin alone in the world).
use crate::{
    data::spells::vanilla::paladin::{
        BLESSING_OF_KINGS, BLESSING_OF_MIGHT, BLESSING_OF_WISDOM, DIVINE_SHIELD, FLASH_OF_LIGHT,
        HOLY_LIGHT, HOLY_SHOCK, JUDGEMENT, LAY_ON_HANDS, SEAL_OF_RIGHTEOUSNESS,
    },
    engine::bt::{
        Bt::{self, CastOnSelf, CastOnTarget, Cmp, HealInjuredParty, HealLowest, InCombat},
        Op::Below,
        Resource::SelfHealthPct,
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

// Any blessing the paladin can already have on itself; if none is present, reapply Wisdom. Every
// rank of each chain is listed because `engine::bt::cast` down-ranks: a levelling paladin holds a
// low rank, and an omitted rank is a level band in which the bot re-blesses itself every GCD.
// (19742 is Blessing of Wisdom *rank 1*, not the Greater version an older comment here claimed.)
const BLESSING_RANKS: &[SpellId] = &[
    // Blessing of Wisdom ranks 1-6.
    SpellId(19742),
    SpellId(19850),
    SpellId(19852),
    SpellId(19853),
    SpellId(19854),
    BLESSING_OF_WISDOM,
    // Blessing of Might ranks 1-7.
    SpellId(19740),
    SpellId(19834),
    SpellId(19835),
    SpellId(19836),
    SpellId(19837),
    SpellId(19838),
    BLESSING_OF_MIGHT,
    // Blessing of Kings (single rank).
    BLESSING_OF_KINGS,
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
        // Emergency: Lay on Hands on anyone dying.
        HealLowest(LAY_ON_HANDS, 0.10),
        // Bubble self at critical health: upstream `HolyPaladinStrategy`'s "critical health" →
        // "divine shield" (ACTION_EMERGENCY + 1), `AiPlayerbot.CriticalHealth` = 25.
        Seq!(Cmp(SelfHealthPct, Below(25)), CastOnSelf(DIVINE_SHIELD)),
        // Critical heals.
        HealLowest(HOLY_LIGHT, 0.30),
        HealInjuredParty(HOLY_LIGHT, 0.30),
        HealLowest(HOLY_SHOCK, 0.40),
        HealInjuredParty(HOLY_SHOCK, 0.40),
        // Medium heals.
        HealLowest(HOLY_LIGHT, 0.65),
        HealInjuredParty(HOLY_LIGHT, 0.65),
        // Efficient top-off.
        HealLowest(FLASH_OF_LIGHT, 0.85),
        HealInjuredParty(FLASH_OF_LIGHT, 0.85),
        // Maintain self blessing.
        Seq!(
            Bt::self_missing_any_rank(BLESSING_RANKS),
            CastOnSelf(BLESSING_OF_WISDOM),
        ),
        // Nobody needs a heal: damage.
        offdps(),
    )
}

/// A holy paladin's damage below its heals: judge the seal it carries, re-seal when it has none.
/// Gated on [`crate::classes::offdps_gate`]. Upstream's holy strategy carries the seal + judgement
/// pair itself (with Seal of Light); Seal of Righteousness is the damage seal every paladin trains
/// at level 1, which is what a lone healer needs to kill its mob. The melee swing between them is
/// the engage's (`tick_engage_target` swings for a wild solo holy paladin).
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/paladin/HolyPaladinStrategy.cpp
/// `HolyPaladinStrategy::InitCombatTriggers` (`seal of light` +2, `judgement`).
fn offdps<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat,
        crate::classes::offdps_gate(),
        Sel!(
            Seq!(
                Bt::self_missing_any_rank(super::retribution::SEAL_RANKS).not(),
                CastOnTarget(JUDGEMENT),
            ),
            Seq!(
                Bt::self_missing_any_rank(super::retribution::SEAL_RANKS),
                CastOnSelf(SEAL_OF_RIGHTEOUSNESS),
            ),
        ),
    )
}
