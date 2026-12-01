use crate::{Sel, Seq};
/// Restoration Shaman behavior tree (Classic / Vanilla).
///
/// Priority: Mana Spring Totem → Nature's Swiftness panic → critical heals →
///   fast heals → Chain Heal when multiple hurt → sustained heals → damage (`offdps`) → Purge
use crate::{
    data::spells::vanilla::shaman::{
        CHAIN_HEAL, EARTH_SHOCK, FLAME_SHOCK, HEALING_WAVE, LESSER_HEALING_WAVE, LIGHTNING_BOLT,
        NATURE_SWIFTNESS, PURGE,
    },
    engine::aura_helpers::FLAME_SHOCK_RANKS,
    engine::bt::Bt::{
        self, CastOnSelf, CastOnTarget, DropConfiguredTotems, GroupMembersBelow, HealInjuredParty,
        HealLowest, InCombat, TargetIsCasting,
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
        // `co +boost` burst cooldowns (shaman-wide list).
        super::boost(),
        // Totem upkeep driven by per-bot preferences
        // (see `bot::class_prefs::ShamanPrefs`).
        Bt::throttle(2_000, DropConfiguredTotems),
        // Nature's Swiftness panic window for instant critical heal.
        Seq!(
            GroupMembersBelow(1, 0.20),
            Bt::self_missing(NATURE_SWIFTNESS),
            CastOnSelf(NATURE_SWIFTNESS),
        ),
        // Critical heals.
        HealLowest(HEALING_WAVE, 0.30),
        HealInjuredParty(HEALING_WAVE, 0.30),
        // Fast heals.
        HealLowest(LESSER_HEALING_WAVE, 0.55),
        HealInjuredParty(LESSER_HEALING_WAVE, 0.55),
        // Chain Heal when multiple hurt.
        Seq!(
            GroupMembersBelow(2, 0.75),
            HealInjuredParty(CHAIN_HEAL, 0.75),
        ),
        // Sustained.
        HealLowest(HEALING_WAVE, 0.80),
        HealInjuredParty(HEALING_WAVE, 0.80),
        // Nobody needs a heal: damage.
        offdps(),
        // Purge enemy buffs.
        Seq!(InCombat, CastOnTarget(PURGE)),
    )
}

/// A restoration shaman's damage below its heals: Earth Shock to interrupt a cast, Flame Shock
/// kept up, Lightning Bolt. Gated on [`crate::classes::offdps_gate`]. Upstream gives the resto tab
/// `offdps` (`AiFactory`), but the shaman has no `ShamanOffdpsStrategy` of its own, so the actions
/// are the class's base ones its elemental tree also uses.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/AiFactory.cpp
/// `AiFactory::AddDefaultCombatStrategies` (shaman tab 2: `restoration` + `offdps`).
fn offdps<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat,
        crate::classes::offdps_gate(),
        Sel!(
            Seq!(TargetIsCasting, CastOnTarget(EARTH_SHOCK)),
            Seq!(
                Bt::target_missing_any_rank(FLAME_SHOCK_RANKS),
                CastOnTarget(FLAME_SHOCK),
            ),
            CastOnTarget(LIGHTNING_BOLT),
        ),
    )
}
