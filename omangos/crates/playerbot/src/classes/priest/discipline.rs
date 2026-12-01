use crate::{Sel, Seq};
/// Discipline Priest behavior tree (Classic / Vanilla).
///
/// Hybrid spec — proactive PW:Shield and Inner Fire, heals like Holy with more mitigation. Alone
/// in the world it does the priest damage below its heals (see `priest::offdps`).
use crate::{
    data::spells::vanilla::priest::{FADE, INNER_FIRE, POWER_WORD_SHIELD, RENEW},
    engine::aura_helpers::{INNER_FIRE_RANKS, POWER_WORD_SHIELD_RANKS},
    engine::bt::{
        Bt::{self, CastOnSelf, Cmp, HealInjuredParty, HealLowest},
        Op::AtLeast,
        Resource::AttackerCount,
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::World;

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (priest-wide list).
        super::boost(),
        // Maintain Inner Fire.
        Seq!(
            Bt::self_missing_any_rank(INNER_FIRE_RANKS),
            CastOnSelf(INNER_FIRE)
        ),
        // Fade aggro dump.
        Seq!(Cmp(AttackerCount, AtLeast(1)), CastOnSelf(FADE)),
        // Shield self while a mob is on it (upstream "target of attacker" → "power word: shield",
        // ACTION_HIGH) — read off the attackers, whatever its health.
        Seq!(
            Bt::TargetOfAttacker,
            Bt::self_missing_any_rank(POWER_WORD_SHIELD_RANKS),
            CastOnSelf(POWER_WORD_SHIELD),
        ),
        // Critical heals.
        super::heal_lowest(super::FLASH_HEAL_CHAIN, 0.40),
        super::heal_party(super::FLASH_HEAL_CHAIN, 0.40),
        // Sustained heals.
        super::heal_lowest(super::GREATER_HEAL_CHAIN, 0.65),
        super::heal_party(super::GREATER_HEAL_CHAIN, 0.65),
        // HoT top-off.
        HealInjuredParty(RENEW, 0.85),
        HealLowest(RENEW, 0.85),
        // Nobody needs a heal: damage (alone in the world; see `priest::offdps`).
        super::offdps(),
    )
}
