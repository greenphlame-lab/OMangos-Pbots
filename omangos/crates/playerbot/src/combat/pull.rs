//! The ranged pull: the per-class pull action, its range, the pull record, and ending a pull.
//!
//! A pull opens combat on one mob from range so it comes to the bot (or, with `pull back`, to where
//! the bot stood) instead of the bot running in. The bot walks into the pull action's range, stops,
//! fires the class pull action (a shot, a sting, a judgement, a spell), and — while the pull lasts —
//! does nothing else: no target switch, no positioning, no leash. The record that drives it is
//! [`PullState`], kept on the bot's blackboard; the behaviour-tree leaf is `Bt::Pull`.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/PullStrategy.{h,cpp}
//! (`PullStrategy`, `PullMultiplier`), strategy/actions/PullActions.cpp (`PullRequestAction`,
//! `PullStartAction`, `PullAction`, `PullEndAction`), strategy/triggers/PullTriggers.cpp
//! (`PullEndTrigger`), strategy/triggers/GenericTriggers.cpp `ReturnToPullPositionTrigger` and
//! strategy/actions/PositionAction.cpp `ReturnToPullPositionAction`.

use crate::bot::settings::{BotStateKind, StrategyFlags, StrategySet};
use crate::bot::state::PlayerClass;
use crate::data::spells::vanilla::{druid, hunter, paladin, ranged as shoot, shaman};
use crate::data::spells::wotlk::deathknight;
use crate::engine::blackboard::Blackboard;
use playerbot_world::{CONTACT_DISTANCE, PetReactState, SpellId, UnitHandle, World};

/// A pull lasts at most this long from its request (or from its last successful pull action, which
/// re-arms it so the bot has time to walk back). upstream: `PullStrategy::GetMaxPullTime` (15 s).
pub const MAX_PULL_TIME_MS: u64 = 15_000;

/// A pulled mob that is still not targeting the bot this long into the pull is not coming: the pull
/// ends. upstream: `PullEndTrigger::IsActive` (`secondsSincePullStarted >= 10 && target->GetTarget()
/// != bot`).
pub const NOT_COMING_MS: u64 = 10_000;

/// How close a pulled creature is to the bot when it has arrived: the creature melee reach plus a
/// yard of slack ("sometimes creatures can reach slightly more than normal attack distance").
/// upstream: `PullEndTrigger::IsActive` `ATTACK_DISTANCE + BASE_MELEERANGE_OFFSET + 1`
/// (5 + 4/3 + 1).
pub const CREATURE_MELEE_RANGE: f32 = 5.0 + 4.0 / 3.0 + 1.0;

/// The approach stops this much inside the pull action's range, so a mob that wanders a little
/// does not walk out of it. upstream: `ReachPullAction::Qualify` (`threshold = 5.0f`).
const REACH_PULL_THRESHOLD: f32 = 5.0;

/// A pull target farther than this many react distances is refused ("The target is too far away").
/// upstream: `PullRequestAction::Execute` (`sPlayerbotAIConfig.reactDistance * 3`).
pub const MAX_PULL_REACT_DISTANCES: f32 = 3.0;

/// `ITEM_SUBCLASS_WEAPON_BOW`.
const SUBCLASS_BOW: u32 = 2;
/// `ITEM_SUBCLASS_WEAPON_GUN`.
const SUBCLASS_GUN: u32 = 3;
/// `ITEM_SUBCLASS_WEAPON_THROWN`.
const SUBCLASS_THROWN: u32 = 16;
/// `ITEM_SUBCLASS_WEAPON_CROSSBOW`.
const SUBCLASS_CROSSBOW: u32 = 18;
/// The ranged equipment slot index `bot_equipped_weapon_subclass` takes.
const RANGED_SLOT: u8 = 2;

/// The druid's shapeshift form ids (`ShapeshiftForm`): cat, bear, dire bear.
const FORM_CAT: u8 = 1;
const FORM_BEAR: u8 = 5;
const FORM_DIRE_BEAR: u8 = 8;

/// Where a pull stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullPhase {
    /// Walking into range / about to fire: the pull action has not landed yet.
    Approach,
    /// The pull action landed: holding (plain `pull`) for the mob to come.
    Pulled,
    /// The pull action landed and the mob is coming: walking back to the pull position.
    Returning,
}

/// The one pull a bot is making — upstream's `PullStrategy` fields (`pull target` value, the
/// `"pull"` position entry, `pullStartTime`, `pendingToStart`, `petReactState`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PullState {
    /// The mob being pulled. upstream: the `pull target` value.
    pub target: UnitHandle,
    /// `pull back`: walk back to [`Self::position`] once the mob is coming, even without the `pull
    /// back` strategy (which makes every pull return).
    pub return_after: bool,
    /// Where the bot stood when the pull was requested — where a returning pull walks back to.
    /// upstream: the `"pull"` entry of the `position` value, set by `PullRequestAction`.
    pub position: Option<(f32, f32, f32)>,
    /// How far the pull has got.
    pub phase: PullPhase,
    /// When the pull timer was last armed (request, then each landed pull action), ms.
    /// upstream: `pullStartTime`.
    pub timer_ms: u64,
    /// Whether the pull start ran (the pet set passive). upstream: `!pendingToStart`.
    pub started: bool,
    /// The stance the pet had before the pull set it passive, restored at the end.
    /// upstream: `petReactState`.
    pub pet_react: Option<PetReactState>,
}

impl PullState {
    /// A fresh pull of `target` requested at `now_ms` with the bot standing at `position`.
    #[must_use]
    pub const fn new(
        target: UnitHandle,
        return_after: bool,
        position: (f32, f32, f32),
        now_ms: u64,
    ) -> Self {
        Self {
            target,
            return_after,
            position: Some(position),
            phase: PullPhase::Approach,
            timer_ms: now_ms,
            started: false,
            pet_react: None,
        }
    }

    /// Whether the pull action has landed.
    #[must_use]
    pub const fn landed(&self) -> bool {
        !matches!(self.phase, PullPhase::Approach)
    }
}

/// Something the bot casts once at the start of a pull, so the pull action can follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrePull {
    /// Druid feral: shift into (dire) bear form for Faerie Fire (Feral). upstream: `"dire bear
    /// form"`, whose alternative is `"bear form"` (`DruidStrategy.cpp` `dire_bear_form`).
    BearForm,
    /// Paladin: a Seal of Righteousness to judge. upstream: `"seal of righteousness"`.
    SealOfRighteousness,
}

/// The class pull action: what the bot fires to pull, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullAction {
    /// upstream's action name, quoted in the "Can't perform pull action" refusal.
    pub name: &'static str,
    /// The spell fired (any rank — it is cast at the bot's highest known rank).
    pub spell: SpellId,
    /// Whether the action fires from the ranged weapon slot (so a bot with nothing there cannot
    /// make it).
    pub needs_ranged_weapon: bool,
    /// What to cast first, if anything.
    pub pre: Option<PrePull>,
}

/// The pull action of a bot of `class` with `strategies`, reading its ranged slot through `world`.
///
/// upstream: the class `"pull"` strategy factories (`WarriorAiObjectContext.cpp` & co., the
/// `MANGOSBOT_ZERO` arms): warrior / rogue / mage / warlock / priest `"shoot"`, druid `"faerie
/// fire"` + pre `"dire bear form"`, hunter `"serpent sting"`, paladin `"judgement"` + pre `"seal of
/// righteousness"`, shaman `"lightning bolt"`, death knight `"icy touch"`; then
/// `PullStrategy::GetPullActionName` (the feral Faerie Fire for a feral druid that knows it, whose
/// bear-form pre only applies to that variant — `GetPreActionName`) and
/// `PullStrategy::GetSpellName` (the shoot spell matching the ranged weapon).
#[must_use]
pub fn pull_action<W: World + 'static>(
    world: &W,
    class: PlayerClass,
    strategies: &StrategySet,
) -> PullAction {
    let plain = |name, spell| PullAction {
        name,
        spell,
        needs_ranged_weapon: false,
        pre: None,
    };
    match class {
        PlayerClass::Warrior
        | PlayerClass::Rogue
        | PlayerClass::Mage
        | PlayerClass::Warlock
        | PlayerClass::Priest => PullAction {
            name: "shoot",
            spell: match world.bot_equipped_weapon_subclass(RANGED_SLOT) {
                SUBCLASS_GUN => shoot::SHOOT_GUN,
                SUBCLASS_BOW => shoot::SHOOT_BOW,
                SUBCLASS_CROSSBOW => shoot::SHOOT_CROSSBOW,
                SUBCLASS_THROWN => shoot::THROW,
                _ => shoot::SHOOT,
            },
            needs_ranged_weapon: true,
            pre: None,
        },
        PlayerClass::Druid => {
            let feral_spec = strategies.has(BotStateKind::Combat, StrategyFlags::TANK_FERAL)
                || strategies.has(BotStateKind::Combat, StrategyFlags::DPS_FERAL);
            if feral_spec && world.knows_spell(world.highest_known_rank(druid::FAERIE_FIRE_FERAL)) {
                PullAction {
                    name: "faerie fire (feral)",
                    spell: druid::FAERIE_FIRE_FERAL,
                    needs_ranged_weapon: false,
                    pre: Some(PrePull::BearForm),
                }
            } else {
                plain("faerie fire", druid::FAERIE_FIRE)
            }
        }
        PlayerClass::Hunter => PullAction {
            name: "serpent sting",
            spell: hunter::SERPENT_STING,
            needs_ranged_weapon: true,
            pre: None,
        },
        PlayerClass::Paladin => PullAction {
            name: "judgement",
            spell: paladin::JUDGEMENT,
            needs_ranged_weapon: false,
            pre: Some(PrePull::SealOfRighteousness),
        },
        PlayerClass::Shaman => plain("lightning bolt", shaman::LIGHTNING_BOLT),
        PlayerClass::DeathKnight => plain("icy touch", deathknight::ICY_TOUCH),
    }
}

/// Whether the bot can make `action` at all: the spell is known, and a ranged-slot action has a
/// ranged weapon to fire. upstream: `PullStrategy::CanDoPullAction` (with the ranged-slot test
/// narrowed to ranged-slot actions — `docs/porting/UPSTREAM_BUGS.md`, "a classic shaman can never
/// pull").
#[must_use]
pub fn can_do_pull_action<W: World + 'static>(world: &W, action: &PullAction) -> bool {
    if action.needs_ranged_weapon && world.bot_equipped_weapon_subclass(RANGED_SLOT) == u32::MAX {
        return false;
    }
    world.knows_spell(world.highest_known_rank(action.spell))
}

/// The pull action's range: its spell's maximum range less the contact distance, or — for a spell
/// whose range the world does not know — the configured shoot / spell distance. upstream:
/// `PullStrategy::GetRange`.
#[must_use]
pub fn pull_range<W: World + 'static>(world: &W, action: &PullAction) -> f32 {
    let max = spell_range(world, action);
    max.map_or_else(
        || {
            let cfg = crate::config::get();
            if action.name == "shoot" {
                cfg.shoot_distance
            } else {
                cfg.spell_distance
            }
        },
        |max| max - CONTACT_DISTANCE,
    )
}

/// How close the approach walks: the spell range less the reach-pull threshold (never below
/// nothing). upstream: `ReachPullAction` (range from the qualified spell, `Qualify` then takes
/// `threshold` off when the range exceeds it).
#[must_use]
pub fn approach_range<W: World + 'static>(world: &W, action: &PullAction) -> f32 {
    let range = spell_range(world, action).unwrap_or_else(|| pull_range(world, action));
    if range > REACH_PULL_THRESHOLD {
        range - REACH_PULL_THRESHOLD
    } else {
        range
    }
}

/// The pull spell's maximum range, when the world models spell ranges.
fn spell_range<W: World + 'static>(world: &W, action: &PullAction) -> Option<f32> {
    let max = world.spell_max_range(world.highest_known_rank(action.spell));
    (max.is_finite() && max > 0.0 && max < f32::MAX).then_some(max)
}

/// Whether the pre-pull still has to be cast (the form / seal is not up yet), and with which spell.
/// `None` when there is nothing to cast first, or the bot does not know the spell.
#[must_use]
pub fn pre_pull_spell<W: World + 'static>(world: &W, pre: PrePull) -> Option<SpellId> {
    let me = world.bot_self();
    match pre {
        PrePull::BearForm => {
            if matches!(world.unit_shapeshift_form(me), FORM_BEAR | FORM_DIRE_BEAR) {
                return None;
            }
            [druid::DIRE_BEAR_FORM, druid::BEAR_FORM]
                .into_iter()
                .find(|&spell| world.knows_spell(spell))
        }
        PrePull::SealOfRighteousness => {
            let seal = world.highest_known_rank(paladin::SEAL_OF_RIGHTEOUSNESS);
            (world.knows_spell(seal) && !world.has_aura(me, seal)).then_some(seal)
        }
    }
}

/// Whether the bot fights from range. upstream: `PlayerbotAI::IsRanged` (`inGroup = false`): the
/// ranged strategy, else the class — warriors, rogues, paladins and death knights are melee, a druid
/// in cat or bear form is melee, everyone else ranged.
#[must_use]
pub fn is_ranged<W: World + 'static>(
    world: &W,
    class: PlayerClass,
    strategies: &StrategySet,
) -> bool {
    if strategies.has(BotStateKind::Combat, StrategyFlags::RANGED) {
        return true;
    }
    match class {
        PlayerClass::Paladin
        | PlayerClass::Warrior
        | PlayerClass::Rogue
        | PlayerClass::DeathKnight => false,
        PlayerClass::Druid => !matches!(
            world.unit_shapeshift_form(world.bot_self()),
            FORM_CAT | FORM_BEAR | FORM_DIRE_BEAR
        ),
        _ => true,
    }
}

/// End the bot's pull, if it has one: restore the pet's stance (and, when it is not passive, send it
/// at the mob the pull landed on), and drop the record. Returns the ended record. upstream:
/// `PullEndAction::Execute` + `PullStrategy::OnPullEnded`.
pub fn end_pull<W: World + 'static>(world: &mut W, board: &mut Blackboard) -> Option<PullState> {
    let pull = board.pull.take()?;
    if let Some(stance) = pull.pet_react {
        world.set_pet_react_state(stance);
        if stance != PetReactState::Passive && pull.landed() && world.unit_is_alive(pull.target) {
            world.pet_attack(pull.target);
        }
    }
    Some(pull)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::StrategySet;
    use playerbot_world::MockWorld;

    fn world_with_ranged(subclass: Option<u32>) -> MockWorld {
        let mut world = MockWorld::default();
        world.with_state(|s| {
            if let Some(sub) = subclass {
                s.equipped_weapon_subclass.insert(RANGED_SLOT, sub);
            }
        });
        world
    }

    /// upstream `GetSpellName`: the shoot action names the spell of the weapon in the ranged slot.
    #[test]
    fn shoot_follows_the_ranged_weapon() {
        let strategies = StrategySet::default();
        for (sub, spell) in [
            (SUBCLASS_GUN, shoot::SHOOT_GUN),
            (SUBCLASS_BOW, shoot::SHOOT_BOW),
            (SUBCLASS_CROSSBOW, shoot::SHOOT_CROSSBOW),
            (SUBCLASS_THROWN, shoot::THROW),
            (19, shoot::SHOOT),
        ] {
            let world = world_with_ranged(Some(sub));
            let action = pull_action(&world, PlayerClass::Warrior, &strategies);
            assert_eq!(action.spell, spell, "ranged subclass {sub}");
            assert!(action.needs_ranged_weapon);
        }
    }

    /// No ranged weapon: a shooter cannot pull; a paladin, druid or shaman needs none.
    #[test]
    fn only_ranged_slot_actions_need_a_ranged_weapon() {
        let strategies = StrategySet::default();
        let mut world = world_with_ranged(None);
        world.with_state(|s| {
            s.knows_spell.extend([
                shoot::SHOOT.0,
                paladin::JUDGEMENT.0,
                druid::FAERIE_FIRE.0,
                shaman::LIGHTNING_BOLT.0,
            ]);
        });
        let can = |class| can_do_pull_action(&world, &pull_action(&world, class, &strategies));
        assert!(!can(PlayerClass::Mage), "a wandless mage cannot shoot");
        assert!(can(PlayerClass::Paladin));
        assert!(can(PlayerClass::Druid));
        assert!(
            can(PlayerClass::Shaman),
            "lightning bolt needs no ranged weapon (the upstream bug)"
        );
    }

    /// The feral variant only for a feral druid who knows it, and only it brings the bear form.
    #[test]
    fn a_feral_druid_pulls_with_feral_faerie_fire_from_bear_form() {
        let mut feral = StrategySet::default();
        *feral.get_mut(BotStateKind::Combat) = StrategyFlags::TANK_FERAL;
        let mut world = world_with_ranged(None);
        world.with_state(|s| s.knows_spell.insert(druid::FAERIE_FIRE_FERAL.0));
        let action = pull_action(&world, PlayerClass::Druid, &feral);
        assert_eq!(action.spell, druid::FAERIE_FIRE_FERAL);
        assert_eq!(action.pre, Some(PrePull::BearForm));

        let balance = pull_action(&world, PlayerClass::Druid, &StrategySet::default());
        assert_eq!(balance.spell, druid::FAERIE_FIRE);
        assert_eq!(balance.pre, None, "the plain faerie fire has no bear form");
    }

    /// upstream `GetRange`: spell range less the contact distance; the approach stops 5 y further in.
    #[test]
    fn the_pull_range_is_the_spell_range_less_contact() {
        let mut world = world_with_ranged(Some(SUBCLASS_GUN));
        world.with_state(|s| {
            s.spell_max_range.insert(shoot::SHOOT_GUN.0, 30.0);
        });
        let action = pull_action(&world, PlayerClass::Warrior, &StrategySet::default());
        assert!((pull_range(&world, &action) - 29.5).abs() < 1e-4);
        assert!((approach_range(&world, &action) - 25.0).abs() < 1e-4);
    }
}
