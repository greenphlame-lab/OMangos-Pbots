//! Bot initialization — the class/spec kit (strategies, spec from talents) and the per-FSM
//! behaviour trees, assembled from the behaviour registry ([`crate::behaviours`]).
use crate::{
    bot::settings::{BotStateKind, KitContext, StrategyFlags, StrategySet},
    bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec},
    classes,
    engine::behaviour::{Kit, Tree},
};
use playerbot_world::World;

/// Build a `BotState` from its handle, interface, class, and spec.
#[must_use]
pub fn create_bot<W: World + 'static>(
    handle: u64,
    interface: W,
    class: PlayerClass,
    spec: PlayerSpec,
) -> Box<BotState<W>> {
    let role = spec.default_role();
    let trees = build_bot_trees(class, spec);
    let random_bot = interface.factory_is_random_bot();
    let mut state = BotState::new(handle, interface, class, spec, role, trees);
    state.settings.random_bot = random_bot;
    // Layer PlayerBots' per-class default strategies on top of the global
    // `PlayerbotAIConfig.cpp` baseline (empty combat/react/dead slots +
    // `+return,+delayed roll` in nonCombat). This matches PlayerBots'
    // `AiFactory::Add*Strategies` runtime composition — see `playerbots_kit_strategies`
    // for the per-class breakdown ported from `AiFactory.cpp`.
    let kit = configured_kit(class, spec, KitContext::Ungrouped, random_bot);
    state.settings.strategies = kit;
    state.settings.init_strategies = kit;
    apply_kit_derived_settings(&mut state);
    Box::new(state)
}

/// Derive the RTI-mark icon and position stance from the bot's kitted combat
/// strategy flags. Shared by [`create_bot`] and [`rebuild_for_class_spec`] so a
/// re-built bot's `stance ?` / mark behaviour matches a freshly-created one.
fn apply_kit_derived_settings<W: World + 'static>(state: &mut BotState<W>) {
    use crate::bot::settings::PositionStance;
    let combat_flags = state.settings.strategies.get(BotStateKind::Combat);
    // Every bot defaults to skull as its attack target and moon as its CC target — the raid
    // conventions a player already expects, so a fresh group focus-fires the skull and crowd-controls
    // the moon without being told. Icons are 1..=8 (star..skull), matching `parse_rti`/`rti_icon_name`.
    //
    // This is NOT gated on MARK_RTI. The icon feeds two independent things: `AttackRtiPriority`
    // (target selection, always runs) and `mark_rti_subtree` (painting marks), and only the latter
    // is a MARK_RTI behaviour — it carries its own `StrategyEnabled(MARK_RTI)` gate. Tying the icon
    // to that flag left every non-marking bot with no preferred target at all, which is why no bot
    // focused the skull.
    state.settings.preferred_rti_icon = Some(crate::bot::settings::RTI_SKULL);
    state.settings.preferred_cc_rti_icon = Some(crate::bot::settings::RTI_MOON);
    // Position stance follows the kitted flags so `stance ?` reports the correct state.
    state.settings.position_stance = if combat_flags.contains(StrategyFlags::BEHIND)
        && combat_flags.contains(StrategyFlags::CLOSE)
    {
        PositionStance::Turnback
    } else if combat_flags.contains(StrategyFlags::BEHIND) {
        PositionStance::Behind
    } else if combat_flags.contains(StrategyFlags::CLOSE) {
        PositionStance::Tank
    } else {
        PositionStance::Near
    };
}

/// Map a bot's `(class, dominant talent tab, level)` to the [`PlayerSpec`] its AI
/// should run. Mirrors `AiFactory::AddDefaultCombatStrategies`'s tab→spec choice,
/// including the warrior `level < 30 → arms` and the druid feral nuances. The host
/// derives `tab` from `World::bot_get_spec_tab` (the live talent investment with the
/// upstream per-class default fallback).
#[must_use]
pub fn spec_from_tab(class: PlayerClass, tab: u32, level: u8) -> PlayerSpec {
    use PlayerClass as C;
    use PlayerSpec as S;
    match class {
        // tab 2 → prot; tab 0 → arms; tab 1 → arms while sub-30, otherwise fury.
        C::Warrior => match tab {
            2 => S::WarriorProtection,
            0 => S::WarriorArms,
            _ if level < 30 => S::WarriorArms,
            _ => S::WarriorFury,
        },
        C::Paladin => match tab {
            1 => S::PaladinProtection,
            0 => S::PaladinHoly,
            _ => S::PaladinRetribution,
        },
        C::Priest => match tab {
            1 => S::PriestHoly,
            2 => S::PriestShadow,
            _ => S::PriestDiscipline,
        },
        C::Mage => match tab {
            0 => S::MageArcane,
            1 => S::MageFire,
            _ => S::MageFrost,
        },
        C::Shaman => match tab {
            0 => S::ShamanElemental,
            2 => S::ShamanRestoration,
            _ => S::ShamanEnhancement,
        },
        // The feral tank/dps split is a runtime spell/role distinction the single
        // `DruidFeral` spec already covers; balance/resto map straight across.
        C::Druid => match tab {
            1 => S::DruidFeral,
            2 => S::DruidRestoration,
            _ => S::DruidBalance,
        },
        C::Hunter => match tab {
            0 => S::HunterBeastMastery,
            2 => S::HunterSurvival,
            _ => S::HunterMarksmanship,
        },
        C::Rogue => match tab {
            0 => S::RogueAssassination,
            2 => S::RogueSubtlety,
            _ => S::RogueCombat,
        },
        C::Warlock => match tab {
            0 => S::WarlockAffliction,
            1 => S::WarlockDemonology,
            _ => S::WarlockDestruction,
        },
        // Out of scope on Classic, but kept total so the AI never falls back to a
        // foreign-class tree; mirrors the MANGOSBOT_TWO blood/frost/unholy mapping.
        C::DeathKnight => match tab {
            0 => S::DeathKnightBlood,
            1 => S::DeathKnightFrost,
            _ => S::DeathKnightUnholy,
        },
    }
}

/// Rebuild the bot's class/spec, role, behaviour trees, strategy kit, class-prefs
/// and BDI action set in place. Called by the host once live map state reveals the
/// bot's real class (the AI is created class-agnostic before a map is bound — see
/// `MapBotHost::bot_entered`) and whenever its dominant talent tab changes its spec.
///
/// No-ops when the bot already runs `(class, spec)`, so the host can call it on a
/// cheap poll without churn.
pub fn rebuild_for_class_spec<W: World + 'static>(
    bot: &mut BotState<W>,
    class: PlayerClass,
    spec: PlayerSpec,
) {
    if bot.class == class && bot.spec == spec {
        return;
    }
    let role = spec.default_role();
    bot.class = class;
    bot.spec = spec;
    bot.role = role;
    bot.trees = build_bot_trees(class, spec);
    // The kit for the bot's CURRENT group context, so a re-spec of a grouped bot keeps its group kit.
    let kit = configured_kit(class, spec, bot.settings.kit, bot.settings.random_bot);
    bot.settings.strategies = kit;
    bot.settings.init_strategies = kit;
    bot.settings.class_prefs = crate::bot::class_prefs::ClassPrefs::default_for(class, spec);
    apply_kit_derived_settings(bot);
    // available_actions and the personality defaults are class/role-derived, so
    // rebuild the BDI cognitive state for the new identity.
    bot.bdi = crate::bdi::BdiState::new(class, role);
    bot.reset_strategies();
}

/// `PlayerBots` `AiFactory::AddDefaultCombatStrategies` + `AddDefaultNonCombatStrategies`
/// + per-class `AddClassDefaultCombatStrategies` composition.
///
/// Returns a `StrategySet` with the global baseline from
/// `PlayerbotAIConfig.cpp` plus every strategy name the `PlayerBots` kit for
/// `(class, spec)` turns on by default. This is the data side of
/// `PARITY_PLAN` §3.2.
///
/// These flags are the single source of truth for both chat-filter/query
/// responses and BT runtime gating. The old `CombatOrder` bitfield has
/// been removed; `co` commands now read/write the Combat strategy slot
/// directly.
#[must_use]
pub fn kit_strategies(class: PlayerClass, spec: PlayerSpec) -> StrategySet {
    kit_strategies_for(class, spec, KitContext::Ungrouped)
}

/// [`kit_strategies`] for the bot's group context — the `AiFactory` group branches.
///
/// * Every bot: the global baseline, the all-bot combat base (`mount avoid mobs racials default duel
///   pvp assist`) + its class/spec kit, and the non-combat base (`avoid mobs wbuff`).
/// * [`KitContext::Ungrouped`]: + `flee boost` in combat (upstream's `if (!player->GetGroup())`
///   free-bot block) and the free-bot extras out of combat — `guild auction travel`.
/// * [`KitContext::Leader`] / [`KitContext::BotMaster`]: the same extras out of combat (upstream's
///   `!GetGroup() || IsGroupLeader()` and `master->GetPlayerbotAI()` branches add `grind group guild
///   travel rpg maintenance` for both), but no `flee` / `boost` (upstream gives those to ungrouped
///   bots only — the class kits that carry `flee` themselves keep it).
/// * [`KitContext::HumanGroup`]: DESIGN-STRICT — no self-directed extras at all (no `guild auction
///   travel`; the World tree's quest / grind / rpg / fishing fall-through is also gated off for this
///   kit), and `flee` for every class so a critically wounded bot can still panic out of a fight —
///   the `OutNumbered` half of the flee trigger is suppressed for a real player's group (upstream
///   `OutNumberedTrigger`), so this `flee` is the panic trigger only. Upstream instead keeps the
///   random-bot non-combat extras for a free bot with a real master and gives `flee` only per class;
///   both are deliberate deviations (`docs/design/bot-role-and-raid-coordination.md`: bots exist for
///   the human, autonomy ≈ 0 outside the coordinator's tactic).
///
/// Upstream's ungrouped resto-druid `balance ranged -close` tweak is NOT carried: in this port the
/// spec flags select the spec (`spec_from_strategy_flags`), so adding `balance` to a restoration druid
/// would re-spec it on the next strategy edit.
///
/// upstream: `AiFactory::AddDefaultCombatStrategies` (`IsRealPlayer() || IsFreeBot()` →
/// `if (!player->GetGroup()) { flee; boost; }`) and `AiFactory::AddDefaultNonCombatStrategies` (the
/// `!GetGroup() || IsGroupLeader()` / `master->GetPlayerbotAI()` / real-master branches).
#[must_use]
pub fn kit_strategies_for(class: PlayerClass, spec: PlayerSpec, kit: KitContext) -> StrategySet {
    use BotStateKind::{Combat, NonCombat};
    use StrategyFlags as F;

    // Start from the global PlayerBots baseline (empty Combat/Reaction/Dead +
    // NonCombat = RETURN | DELAYED_ROLL | TRAVEL).
    let mut set = StrategySet::playerbots_defaults();

    // ── All-bot combat base — PlayerBots `AiFactory::AddDefaultCombatStrategies`.
    let combat_base =
        F::MOUNT | F::AVOID_MOBS | F::RACIALS | F::DEFAULT | F::DUEL | F::PVP | F::ASSIST;
    let combat_group = match kit {
        // `if (!player->GetGroup()) { flee; boost; }` — a lone bot runs from a fight it is losing.
        KitContext::Ungrouped => F::FLEE | F::BOOST,
        KitContext::Leader | KitContext::BotMaster => F::NONE,
        // Panic at critical HP only — `ShouldFlee` never fires `OutNumbered` for this group. Never
        // for a tank: it runs with the pack it holds and drags it over the group (R11: a led run's
        // warrior tank fled at low health and the Evokers it held followed it onto the healer).
        // upstream gives a grouped tank no `flee` — its class kit has none, and the free bot's
        // `flee` is for an ungrouped one.
        KitContext::HumanGroup if class_strategies(class, spec).contains(F::TANK) => F::NONE,
        KitContext::HumanGroup => F::FLEE,
    };
    *set.get_mut(Combat) = set.get(Combat) | combat_base | combat_group;

    // ── All-bot non-combat base — PlayerBots `AddDefaultNonCombatStrategies` (`wbuff`,
    // `avoid mobs`).
    // `consumables` is ours: upstream leaves its `ConsumableStrategy` to a master's `+consumables`,
    // so its bots never drank an elixir they carried (D25 §6 wires it for every bot).
    *set.get_mut(NonCombat) = set.get(NonCombat) | F::AVOID_MOBS | F::WBUFF | F::CONSUMABLES;
    match kit {
        // The free-bot extras: travel, and `maintenance` (upstream `AiFactory` adds it for a bot with
        // no master or a bot master — never for a human's bot).
        KitContext::Ungrouped | KitContext::Leader | KitContext::BotMaster => {
            *set.get_mut(NonCombat) = set.get(NonCombat) | F::TRAVEL | F::MAINTENANCE;
        }
        KitContext::HumanGroup => set.get_mut(NonCombat).remove(F::TRAVEL),
    }

    // ── Per-class/spec combat additions — delegated to class modules.
    *set.get_mut(Combat) = set.get(Combat) | class_strategies(class, spec);

    set
}

/// [`kit_strategies_for`] with the operator's `[playerbots.strategies]` edit strings applied on top —
/// the random-bot ones for a random bot, the player-bot ones otherwise — exactly where upstream's
/// `AiFactory` calls `ChangeStrategy` after adding the defaults.
///
/// upstream: `AiFactory::AddDefaultCombatStrategies` (`ChangeStrategy(randomBotCombatStrategies |
/// combatStrategies)`), `AddDefaultNonCombatStrategies` (`nonCombatStrategies`),
/// `AddDefaultReactionStrategies` (`reactStrategies`), `AddDefaultDeadStrategies`
#[must_use]
pub fn configured_kit(
    class: PlayerClass,
    spec: PlayerSpec,
    kit: KitContext,
    random_bot: bool,
) -> StrategySet {
    let mut set = kit_strategies_for(class, spec, kit);
    let cfg = crate::config::get();
    let edits = if random_bot {
        [
            (BotStateKind::Combat, &cfg.random_bot_combat_strategies),
            (
                BotStateKind::NonCombat,
                &cfg.random_bot_non_combat_strategies,
            ),
            (BotStateKind::Reaction, &cfg.random_bot_react_strategies),
            (BotStateKind::Dead, &cfg.random_bot_dead_strategies),
        ]
    } else {
        [
            (BotStateKind::Combat, &cfg.combat_strategies),
            (BotStateKind::NonCombat, &cfg.non_combat_strategies),
            (BotStateKind::Reaction, &cfg.react_strategies),
            (BotStateKind::Dead, &cfg.dead_strategies),
        ]
    };
    for (state, names) in edits {
        change_strategy(set.get_mut(state), names);
    }
    set
}

/// Apply a comma-separated `+name` / `-name` / `~name` edit list to one strategy slot. An unsigned
/// entry is ignored and a name this port has no flag for (`custom::say`) is skipped, as upstream
/// skips an unknown strategy. upstream: `Engine::ChangeStrategy`.
fn change_strategy(slot: &mut StrategyFlags, names: &str) {
    for entry in names.split(',') {
        let entry = entry.trim();
        let Some(op) = entry.chars().next() else {
            continue;
        };
        let Some(flags) = StrategyFlags::parse_name(&entry[op.len_utf8()..]) else {
            continue;
        };
        match op {
            '+' => slot.insert(flags),
            '-' => slot.remove(flags),
            '~' => *slot = StrategyFlags(slot.0 ^ flags.0, slot.1 ^ flags.1),
            _ => {}
        }
    }
}

/// The [`KitContext`] the bot's live group state selects.
///
/// A self-botting player's own character (its master is itself) is a leader — upstream's
/// `IsRealPlayer()` takes the free-bot branch. Otherwise any group with a real player in it is a
/// [`KitContext::HumanGroup`] — whoever leads it, since a bot leading a human's party must not wander
/// off on its own errands with the human in tow — and a bot-only group splits into its leader and
/// its followers.
#[must_use]
pub fn kit_context<W: World + 'static>(bot: &BotState<W>) -> KitContext {
    if bot.interface.bot_group_size() == 0 {
        return KitContext::Ungrouped;
    }
    if bot.master_guid == Some(bot.handle) {
        return KitContext::Leader;
    }
    if bot.interface.factory_group_has_real_player() {
        return KitContext::HumanGroup;
    }
    if bot.interface.bot_is_leader() || bot.master_guid.is_none() {
        KitContext::Leader
    } else {
        KitContext::BotMaster
    }
}

/// Rebuild the bot's default strategy kit for its current group context — the port of
/// `PlayerbotAI::ResetStrategies`, run on a master change and on a group join / leave / roster
/// change. The player's own `co` / `nc` / `react` / `de` edits survive it: every flag the player
/// added on top of the old kit stays added and every kit flag they removed stays removed (upstream
/// reloads them from `sPlayerbotDbStore` right after re-adding the defaults). A no-op when the
/// context did not change.
///
/// upstream: `PlayerbotAI::ResetStrategies` (`AddDefault*Strategies` + `sPlayerbotDbStore.Load`),
/// called from `AcceptInvitationAction::Execute` and `PlayerbotAI::UpdateAI`'s master checks.
pub fn rebuild_strategies<W: World + 'static>(bot: &mut BotState<W>) {
    let kit = kit_context(bot);
    if kit == bot.settings.kit {
        return;
    }
    let new_init = configured_kit(bot.class, bot.spec, kit, bot.settings.random_bot);
    let old_init = bot.settings.init_strategies;
    let mut strategies = new_init;
    for state in BotStateKind::ALL {
        let current = bot.settings.strategies.get(state);
        let old = old_init.get(state);
        // The player's delta against the kit it was built from.
        let added = StrategyFlags(current.0 & !old.0, current.1 & !old.1);
        let removed = StrategyFlags(old.0 & !current.0, old.1 & !current.1);
        let slot = strategies.get_mut(state);
        slot.insert(added);
        slot.remove(removed);
    }
    bot.settings.strategies = strategies;
    bot.settings.init_strategies = new_init;
    bot.settings.kit = kit;
}

/// Dispatch to the class module's `default_strategies` for class-specific
/// combat flags. Returns `StrategyFlags::NONE` for mismatched (class, spec).
fn class_strategies(class: PlayerClass, spec: PlayerSpec) -> StrategyFlags {
    use PlayerClass::{
        DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
    };
    match class {
        Warrior => classes::warrior::default_strategies(spec),
        Paladin => classes::paladin::default_strategies(spec),
        Priest => classes::priest::default_strategies(spec),
        Druid => classes::druid::default_strategies(spec),
        Hunter => classes::hunter::default_strategies(spec),
        Mage => classes::mage::default_strategies(spec),
        Rogue => classes::rogue::default_strategies(spec),
        Shaman => classes::shaman::default_strategies(spec),
        Warlock => classes::warlock::default_strategies(spec),
        DeathKnight => classes::deathknight::default_strategies(spec),
    }
}

/// Try to derive a `PlayerSpec` from a strategy flag set. Used when the
/// `MangosBot` addon sends `co +protection,?` to override the bot's spec at
/// runtime. Returns `None` when no spec flag is present or the flag doesn't
/// match the bot's class.
#[must_use]
pub fn spec_from_strategy_flags(class: PlayerClass, flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerClass::{
        DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
    };
    match class {
        Warrior => classes::warrior::spec_from_flags(flags),
        Paladin => classes::paladin::spec_from_flags(flags),
        Priest => classes::priest::spec_from_flags(flags),
        Druid => classes::druid::spec_from_flags(flags),
        Hunter => classes::hunter::spec_from_flags(flags),
        Mage => classes::mage::spec_from_flags(flags),
        Rogue => classes::rogue::spec_from_flags(flags),
        Shaman => classes::shaman::spec_from_flags(flags),
        Warlock => classes::warlock::spec_from_flags(flags),
        DeathKnight => classes::deathknight::spec_from_flags(flags),
    }
}

/// Rebuild the bot's behavior tree and strategies for a new spec.
/// Called when the `MangosBot` addon sends a spec strategy flag toggle
/// (e.g. `co +protection` on a warrior).
pub fn rebuild_for_spec<W: World + 'static>(bot: &mut BotState<W>, new_spec: PlayerSpec) {
    if bot.spec == new_spec {
        return;
    }
    bot.spec = new_spec;
    bot.role = new_spec.default_role();
    bot.trees = build_bot_trees(bot.class, new_spec);
    let kit = configured_kit(
        bot.class,
        new_spec,
        bot.settings.kit,
        bot.settings.random_bot,
    );
    bot.settings.strategies = kit;
    bot.settings.init_strategies = kit;
    bot.settings.class_prefs =
        crate::bot::class_prefs::ClassPrefs::default_for(bot.class, new_spec);
    bot.reset_strategies();
}

/// Build per-FSM behavior trees for a given class/spec, assembled from the behaviour registry
/// ([`crate::behaviours`], design D31).
///
/// Returns a `BotTrees` with separate trees for each `ActiveFsm` state. The tick loop selects
/// which tree to run based on the current FSM state; the encounter overlay is not in these trees —
/// it is ticked after the primary tree at tick time.
pub(crate) fn build_bot_trees<W: World + 'static>(
    class: PlayerClass,
    spec: PlayerSpec,
) -> BotTrees<W> {
    let kit = Kit::new(class, spec);
    BotTrees {
        combat: crate::behaviours::assemble(&kit, Tree::Combat),
        world: crate::behaviours::assemble(&kit, Tree::World),
        dead: crate::behaviours::assemble(&kit, Tree::Dead),
        maintenance: crate::behaviours::assemble(&kit, Tree::Maintenance),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::{BotStateKind, StrategyFlags as F};

    /// Every class/spec kit must at minimum include the all-bot combat
    /// base from `PlayerBots` `AiFactory::AddDefaultCombatStrategies`.
    #[test]
    fn every_kit_has_allbot_combat_base() {
        let combos: &[(PlayerClass, PlayerSpec)] = &[
            (PlayerClass::Warrior, PlayerSpec::WarriorProtection),
            (PlayerClass::Warrior, PlayerSpec::WarriorArms),
            (PlayerClass::Warrior, PlayerSpec::WarriorFury),
            (PlayerClass::Paladin, PlayerSpec::PaladinHoly),
            (PlayerClass::Paladin, PlayerSpec::PaladinProtection),
            (PlayerClass::Paladin, PlayerSpec::PaladinRetribution),
            (PlayerClass::Priest, PlayerSpec::PriestHoly),
            (PlayerClass::Priest, PlayerSpec::PriestDiscipline),
            (PlayerClass::Priest, PlayerSpec::PriestShadow),
            (PlayerClass::Druid, PlayerSpec::DruidBalance),
            (PlayerClass::Druid, PlayerSpec::DruidFeral),
            (PlayerClass::Druid, PlayerSpec::DruidRestoration),
            (PlayerClass::Hunter, PlayerSpec::HunterBeastMastery),
            (PlayerClass::Hunter, PlayerSpec::HunterMarksmanship),
            (PlayerClass::Hunter, PlayerSpec::HunterSurvival),
            (PlayerClass::Mage, PlayerSpec::MageArcane),
            (PlayerClass::Mage, PlayerSpec::MageFire),
            (PlayerClass::Mage, PlayerSpec::MageFrost),
            (PlayerClass::Rogue, PlayerSpec::RogueAssassination),
            (PlayerClass::Rogue, PlayerSpec::RogueCombat),
            (PlayerClass::Rogue, PlayerSpec::RogueSubtlety),
            (PlayerClass::Shaman, PlayerSpec::ShamanElemental),
            (PlayerClass::Shaman, PlayerSpec::ShamanEnhancement),
            (PlayerClass::Shaman, PlayerSpec::ShamanRestoration),
            (PlayerClass::Warlock, PlayerSpec::WarlockAffliction),
            (PlayerClass::Warlock, PlayerSpec::WarlockDemonology),
            (PlayerClass::Warlock, PlayerSpec::WarlockDestruction),
            (PlayerClass::DeathKnight, PlayerSpec::DeathKnightBlood),
            (PlayerClass::DeathKnight, PlayerSpec::DeathKnightFrost),
            (PlayerClass::DeathKnight, PlayerSpec::DeathKnightUnholy),
        ];
        let base = F::MOUNT | F::AVOID_MOBS | F::RACIALS | F::DEFAULT | F::DUEL | F::PVP;
        for (c, s) in combos {
            let set = kit_strategies(*c, *s);
            assert!(
                set.has(BotStateKind::Combat, base),
                "{c:?}/{s:?} missing all-bot combat base"
            );
            // Non-combat base: avoid mobs + wbuff, plus PlayerBots defaults
            // (return + delayed roll).
            let nc_base = F::AVOID_MOBS | F::WBUFF | F::RETURN | F::DELAYED_ROLL;
            assert!(
                set.has(BotStateKind::NonCombat, nc_base),
                "{c:?}/{s:?} missing non-combat base"
            );
        }
    }

    /// Spot-check warrior kits against `PlayerBots` AiFactory.cpp §3.2 exactly.
    #[test]
    fn warrior_kit_strategies_match_playerbots() {
        let prot = kit_strategies(PlayerClass::Warrior, PlayerSpec::WarriorProtection);
        let combat = prot.get(BotStateKind::Combat);
        for f in [
            F::PROTECTION,
            F::TANK_ASSIST,
            F::PULL,
            F::PULL_BACK,
            F::CLOSE,
            F::AOE,
            F::CC,
            F::BUFF,
            F::BOOST,
            F::MOUNT,
            F::AVOID_MOBS,
            F::RACIALS,
            F::DEFAULT,
            F::DUEL,
            F::PVP,
        ] {
            assert!(combat.contains(f), "prot warrior missing {f:?}");
        }

        let arms = kit_strategies(PlayerClass::Warrior, PlayerSpec::WarriorArms);
        for f in [
            F::ARMS,
            F::DPS_ASSIST,
            F::BEHIND,
            F::AOE,
            F::CC,
            F::BUFF,
            F::BOOST,
        ] {
            assert!(
                arms.get(BotStateKind::Combat).contains(f),
                "arms warrior missing {f:?}"
            );
        }
        // Arms must NOT have protection-specific flags.
        assert!(!arms.get(BotStateKind::Combat).contains(F::PROTECTION));
        assert!(!arms.get(BotStateKind::Combat).contains(F::TANK_ASSIST));
    }

    /// Spot-check priest specs — all three share the same generic tail,
    /// but each has its own spec flag and off-spec crossover.
    #[test]
    fn priest_kit_strategies_match_playerbots() {
        let disc = kit_strategies(PlayerClass::Priest, PlayerSpec::PriestDiscipline);
        let disc_c = disc.get(BotStateKind::Combat);
        assert!(disc_c.contains(F::DISCIPLINE));
        assert!(disc_c.contains(F::OFFHEAL));
        assert!(disc_c.contains(F::DPS_ASSIST | F::FLEE | F::CURE | F::RANGED));

        let holy = kit_strategies(PlayerClass::Priest, PlayerSpec::PriestHoly);
        assert!(holy.get(BotStateKind::Combat).contains(F::HOLY));
        assert!(holy.get(BotStateKind::Combat).contains(F::OFFDPS));

        let shadow = kit_strategies(PlayerClass::Priest, PlayerSpec::PriestShadow);
        assert!(shadow.get(BotStateKind::Combat).contains(F::SHADOW));
        assert!(shadow.get(BotStateKind::Combat).contains(F::OFFHEAL));
    }

    #[test]
    fn hunter_kit_strategies_match_playerbots() {
        let surv = kit_strategies(PlayerClass::Hunter, PlayerSpec::HunterSurvival);
        let c = surv.get(BotStateKind::Combat);
        for f in [
            F::SURVIVAL,
            F::DPS_ASSIST,
            F::RANGED,
            F::CC,
            F::AOE,
            F::BUFF,
            F::BOOST,
            F::ASPECT,
            F::STING,
            F::PET,
        ] {
            assert!(c.contains(f), "survival hunter missing {f:?}");
        }
    }

    #[test]
    fn rogue_kit_has_stealth_poisons_and_behind() {
        let sub = kit_strategies(PlayerClass::Rogue, PlayerSpec::RogueSubtlety);
        let c = sub.get(BotStateKind::Combat);
        assert!(c.contains(F::SUBTLETY));
        assert!(c.contains(F::STEALTH));
        assert!(c.contains(F::POISONS));
        assert!(c.contains(F::BEHIND));
        assert!(c.contains(F::CLOSE));
    }

    #[test]
    fn deathknight_kit_has_dksquest_and_spec_aoe() {
        let frost = kit_strategies(PlayerClass::DeathKnight, PlayerSpec::DeathKnightFrost);
        let c = frost.get(BotStateKind::Combat);
        assert!(c.contains(F::FROST));
        assert!(c.contains(F::FROST_AOE));
        assert!(c.contains(F::DKSQUEST));

        let unh = kit_strategies(PlayerClass::DeathKnight, PlayerSpec::DeathKnightUnholy);
        assert!(unh.get(BotStateKind::Combat).contains(F::UNHOLY));
        assert!(unh.get(BotStateKind::Combat).contains(F::UNHOLY_AOE));
    }

    /// `spec_from_tab` must reproduce `AiFactory::AddDefaultCombatStrategies`'s
    /// tab→spec choice for every class (level 60, no warrior level gate engaged).
    #[test]
    fn spec_from_tab_matches_aifactory_mapping() {
        use PlayerClass as C;
        use PlayerSpec as S;
        let cases: &[(C, u32, PlayerSpec)] = &[
            (C::Warrior, 0, S::WarriorArms),
            (C::Warrior, 1, S::WarriorFury),
            (C::Warrior, 2, S::WarriorProtection),
            (C::Paladin, 0, S::PaladinHoly),
            (C::Paladin, 1, S::PaladinProtection),
            (C::Paladin, 2, S::PaladinRetribution),
            (C::Priest, 0, S::PriestDiscipline),
            (C::Priest, 1, S::PriestHoly),
            (C::Priest, 2, S::PriestShadow),
            (C::Mage, 0, S::MageArcane),
            (C::Mage, 1, S::MageFire),
            (C::Mage, 2, S::MageFrost),
            (C::Shaman, 0, S::ShamanElemental),
            (C::Shaman, 1, S::ShamanEnhancement),
            (C::Shaman, 2, S::ShamanRestoration),
            (C::Druid, 0, S::DruidBalance),
            (C::Druid, 1, S::DruidFeral),
            (C::Druid, 2, S::DruidRestoration),
            (C::Hunter, 0, S::HunterBeastMastery),
            (C::Hunter, 1, S::HunterMarksmanship),
            (C::Hunter, 2, S::HunterSurvival),
            (C::Rogue, 0, S::RogueAssassination),
            (C::Rogue, 1, S::RogueCombat),
            (C::Rogue, 2, S::RogueSubtlety),
            (C::Warlock, 0, S::WarlockAffliction),
            (C::Warlock, 1, S::WarlockDemonology),
            (C::Warlock, 2, S::WarlockDestruction),
        ];
        for &(class, tab, want) in cases {
            assert_eq!(
                spec_from_tab(class, tab, 60),
                want,
                "{class:?} tab {tab} should map to {want:?}"
            );
        }
    }

    /// A sub-30 warrior with the fury tab still runs arms — the upstream
    /// `GetLevel() < 30 || tab == 0` arms branch wins before fury.
    #[test]
    fn warrior_fury_tab_runs_arms_below_level_30() {
        assert_eq!(
            spec_from_tab(PlayerClass::Warrior, 1, 29),
            PlayerSpec::WarriorArms
        );
        // At 30+ the fury tab maps to fury.
        assert_eq!(
            spec_from_tab(PlayerClass::Warrior, 1, 30),
            PlayerSpec::WarriorFury
        );
    }
}

#[cfg(test)]
mod kit_context_tests {
    use super::*;
    use crate::bot::settings::{BotStateKind, StrategyFlags as F};

    /// A tank in a real player's group gets no panic `flee`: running drags the pack it holds onto
    /// the group. Its DPS still panic out.
    #[test]
    fn a_tank_in_a_human_group_never_flees() {
        for (class, spec) in [
            (PlayerClass::Warrior, PlayerSpec::WarriorProtection),
            (PlayerClass::Paladin, PlayerSpec::PaladinProtection),
        ] {
            let kit = kit_strategies_for(class, spec, KitContext::HumanGroup);
            assert!(!kit.get(BotStateKind::Combat).contains(F::FLEE), "{spec:?}");
        }
        let dps = kit_strategies_for(
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            KitContext::HumanGroup,
        );
        assert!(dps.has(BotStateKind::Combat, F::FLEE));
    }

    /// The `AiFactory` group branches: the base `flee` only for a lone bot, the free-bot non-combat
    /// extras for every bot-only context, and none of them for a real player's group — which keeps
    /// the panic `flee` for every class.
    #[test]
    fn each_group_context_gets_its_aifactory_branch() {
        let kit = |ctx| kit_strategies_for(PlayerClass::Warrior, PlayerSpec::WarriorArms, ctx);
        let extras = F::TRAVEL;

        let solo = kit(KitContext::Ungrouped);
        assert!(solo.has(BotStateKind::Combat, F::FLEE | F::BOOST));
        assert!(solo.has(BotStateKind::NonCombat, extras));

        for ctx in [KitContext::Leader, KitContext::BotMaster] {
            let set = kit(ctx);
            assert!(!set.get(BotStateKind::Combat).contains(F::FLEE), "{ctx:?}");
            assert!(set.has(BotStateKind::NonCombat, extras), "{ctx:?}");
        }

        let human = kit(KitContext::HumanGroup);
        assert!(human.has(BotStateKind::Combat, F::FLEE));
        assert!(!human.get(BotStateKind::NonCombat).contains(F::TRAVEL));
        // The class kit and the all-bot base are untouched by the group branch.
        assert!(human.has(BotStateKind::Combat, F::ARMS | F::DPS_ASSIST | F::ASSIST));
    }
}

/// The operator's `[playerbots.strategies]` edit strings shape the default kit — the random-bot
/// strings for a random bot, the player-bot ones otherwise. upstream: `AiFactory`'s
/// `ChangeStrategy(sPlayerbotAIConfig.*Strategies)` calls; `Engine::ChangeStrategy`.
#[cfg(test)]
mod configured_kit_tests {
    use super::{change_strategy, configured_kit};
    use crate::bot::settings::{BotStateKind, KitContext, StrategyFlags};
    use crate::bot::state::{PlayerClass, PlayerSpec};

    #[test]
    fn an_edit_list_adds_removes_toggles_and_skips_what_it_cannot_name() {
        let mut slot = StrategyFlags::AVOID_MOBS | StrategyFlags::FLEE;
        change_strategy(
            &mut slot,
            "+threat, -avoid mobs,~flee,~boost,+custom::say,assist",
        );
        assert!(slot.contains(StrategyFlags::THREAT));
        assert!(slot.contains(StrategyFlags::BOOST));
        assert!(!slot.contains(StrategyFlags::AVOID_MOBS));
        assert!(!slot.contains(StrategyFlags::FLEE));
        assert!(
            !slot.contains(StrategyFlags::ASSIST),
            "an unsigned entry is ignored, as upstream"
        );
    }

    #[test]
    fn random_bots_and_player_bots_take_their_own_strings() {
        let mut cfg = crate::config::BotConfigToml::default().into_flat();
        cfg.combat_strategies = "+threat".to_owned();
        cfg.random_bot_combat_strategies = "-threat,+custom::say".to_owned();
        cfg.random_bot_non_combat_strategies = "-travel".to_owned();
        crate::config::install(cfg);

        let alt = configured_kit(
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            KitContext::Ungrouped,
            false,
        );
        let random = configured_kit(
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            KitContext::Ungrouped,
            true,
        );
        assert!(alt.has(BotStateKind::Combat, StrategyFlags::THREAT));
        assert!(!random.has(BotStateKind::Combat, StrategyFlags::THREAT));
        assert!(alt.has(BotStateKind::NonCombat, StrategyFlags::TRAVEL));
        assert!(!random.has(BotStateKind::NonCombat, StrategyFlags::TRAVEL));
    }
}
