use playerbot_world::World;
pub mod discipline;
pub mod holy;
pub mod shadow;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::priest::{
        FLASH_HEAL, GREATER_HEAL, HEAL, HOLY_FIRE, INNER_FIRE, INNER_FOCUS, LESSER_HEAL,
        POWER_WORD_FORTITUDE, SHADOW_WORD_PAIN, SMITE,
    },
    engine::{
        aura_helpers::{INNER_FIRE_RANKS, PW_FORTITUDE_RANKS},
        bt::Bt::{
            self, CastOnSelf, CastOnTarget, HealInjuredParty, HealLowest, InCombat, StrategyEnabled,
        },
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};
use playerbot_world::SpellId;

/// The critical heal and its fall-backs: Flash Heal, else Greater Heal, else Heal, else Lesser
/// Heal. A levelling priest learns Flash Heal at 20 and Greater Heal at 40, so a tree that named
/// only those two left every priest below 20 with no heal at all (the live capture: a level-12 holy
/// priest died at full mana without casting once). `cast` down-ranks within a chain; this walks
/// across chains, as upstream's action alternatives do.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/priest/PriestStrategy.cpp
/// `PriestStrategyActionNodeFactory` (`flash heal` → `greater heal` → `heal` → `lesser heal`).
pub(crate) const FLASH_HEAL_CHAIN: &[SpellId] = &[FLASH_HEAL, GREATER_HEAL, HEAL, LESSER_HEAL];
/// The sustained heal and its fall-backs: Greater Heal, else Heal, else Lesser Heal.
/// upstream: `PriestStrategyActionNodeFactory` (`greater heal` → `heal` → `lesser heal`).
pub(crate) const GREATER_HEAL_CHAIN: &[SpellId] = &[GREATER_HEAL, HEAL, LESSER_HEAL];

/// `HealLowest` down `chain`: the first heal of it the bot can cast on the lowest-health member
/// (itself included) under `threshold`.
#[must_use]
pub fn heal_lowest<W: World + 'static>(chain: &[SpellId], threshold: f32) -> Bt<W> {
    Bt::Sel(chain.iter().map(|&s| HealLowest(s, threshold)).collect())
}

/// `HealInjuredParty` down `chain` (party members only).
#[must_use]
pub fn heal_party<W: World + 'static>(chain: &[SpellId], threshold: f32) -> Bt<W> {
    Bt::Sel(
        chain
            .iter()
            .map(|&s| HealInjuredParty(s, threshold))
            .collect(),
    )
}

/// Shadow Word: Pain ranks 1-8 (the `DoT` upkeep check).
pub(crate) const SW_PAIN_RANKS: &[SpellId] = &[
    SpellId(589),
    SpellId(594),
    SpellId(970),
    SpellId(992),
    SpellId(2767),
    SpellId(10892),
    SpellId(10893),
    SpellId(10894),
];

/// A healing priest's damage, below every heal in its rotation: Shadow Word: Pain kept up on the
/// target, then Holy Fire, then Smite (the wand is the engage's auto-shot). Gated on
/// [`crate::classes::offdps_gate`], so a holy priest has it as upstream's `offdps` and any healing
/// priest alone in the world kills its own mob.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/priest/PriestStrategy.cpp
/// `PriestOffdpsStrategy::InitCombatTriggers` (`shadow word: pain` +3, `holy fire` +2, `smite` +1,
/// `shoot` on no mana).
#[must_use]
pub fn offdps<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat,
        crate::classes::offdps_gate(),
        Sel!(
            Seq!(
                Bt::target_missing_any_rank(SW_PAIN_RANKS),
                CastOnTarget(SHADOW_WORD_PAIN),
            ),
            CastOnTarget(HOLY_FIRE),
            CastOnTarget(SMITE),
        ),
    )
}

const BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party(POWER_WORD_FORTITUDE, PW_FORTITUDE_RANKS),
    GroupBuff::on_self(INNER_FIRE, INNER_FIRE_RANKS),
];

/// `co +boost` burst subtree — priest offensive cooldowns.
///
/// Gated on the bot not already carrying Inner Focus: the reference declares it with `BUFF_TRIGGER`,
/// so `InnerFocusTrigger::IsActive` is `!ai->HasAura(spell, target)`. Inner Focus persists until a
/// cast consumes it, so without the gate this subtree — the first child of every priest spec's
/// combat `Sel!` — succeeds on every tick and the rotation below never runs.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`, driving `PriestTriggers.h`'s `BUFF_TRIGGER(InnerFocusTrigger, ...)`.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Bt::self_missing(INNER_FOCUS),
        CastOnSelf(INNER_FOCUS),
    )
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{PriestDiscipline, PriestHoly, PriestShadow};
    match spec {
        PriestHoly => holy::build_tree(fsm),
        PriestDiscipline => discipline::build_tree(fsm),
        PriestShadow => shadow::build_tree(fsm),
        _ => unreachable!("non-priest spec passed to priest::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` priest branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{PriestDiscipline, PriestHoly, PriestShadow};
    use StrategyFlags as F;
    let common =
        F::DPS_ASSIST | F::FLEE | F::CURE | F::RANGED | F::CC | F::BUFF | F::AOE | F::BOOST;
    match spec {
        PriestDiscipline => F::DISCIPLINE | F::OFFHEAL | common,
        PriestHoly => F::HOLY | F::OFFDPS | common,
        PriestShadow => F::SHADOW | F::OFFHEAL | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a priest `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{PriestDiscipline, PriestHoly, PriestShadow};
    use StrategyFlags as F;
    if flags.contains(F::DISCIPLINE) {
        return Some(PriestDiscipline);
    }
    if flags.contains(F::HOLY) {
        return Some(PriestHoly);
    }
    if flags.contains(F::SHADOW) {
        return Some(PriestShadow);
    }
    None
}
