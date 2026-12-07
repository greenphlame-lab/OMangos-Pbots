//! The bot's direct decision policy — the "brain" that replaces the BDI (desire-scoring) → GOAP
//! (planning) → mode-gated behaviour-tree indirection for target acquisition and engagement.
//!
//! The old pipeline scored desires, planned over them, and then let a fixed mode-gated tree
//! fall-through decide what actually happened — so the intent ("fight the mob next to me" / "assist
//! the master") was computed and then thrown away, and a stack of anti-wedge watchdogs
//! (`promote_engage_target`, `abandon_unreachable_focus`, `anti_deadlock_watchdog`) papered over the
//! stale state it left behind. This module makes ONE direct, stateless decision each tick: what
//! should this bot be fighting? It seeds that target into `settings.focus_target`, which trips the
//! combat FSM (`has_engagement`) so the existing class rotation / reactive / targeting leaves engage
//! it with full fidelity — exactly the command path a `.attack` order already uses.
//!
//! Because it is stateless (re-evaluated from live perception every tick), it cannot wedge on stale
//! state the way the watchdogs were built to rescue: with nothing to fight it simply clears the
//! focus and the bot drops back to the World-FSM follow / grind / travel behaviour.
//!
//! Priority is: (1) DEFEND SELF — fight back against whatever is hitting the bot; then (2) DEFEND THE
//! GROUP — peel a mob off any groupmate under attack. Both of these run in EITHER mode, so a bot in a
//! bot-only party assists its fellows just as one led by a human does. Only when nothing is
//! threatening the bot or its group does the mode split decide what to pursue (see `bot/tick.rs` for
//! how `master_guid` is resolved — it is the authoritative core leader, so a bot-led group follows
//! its promoted leader while that leader itself stays autonomous):
//! - Following a group leader → assist the leader's target.
//! - Autonomous → NOTHING. The bot does NOT proactively pull. Engagement is DIRECTED-only: a bot
//!   fights only what it (or its group) is reacting to, or what its master/coordinator points it at —
//!   never a grind / quest mob it self-selected. An autonomous bot with nothing on it drops to the
//!   World FSM's ambient follow / travel. This is the scripted-coordination law — bots exist for
//!   humans and don't wage their own aimless war on the wildlife (see
//!   `docs/design/bot-role-and-raid-coordination.md`).
//!
//! This module owns COMBAT target selection only. The out-of-combat purpose layer — gathering
//! (herb/mine/skin), professions, AH, and travel — lives in the World-FSM behaviour tree + the
//! `travel::planner` need table and runs whenever this returns `None`.

use playerbot_world::{UnitHandle, World};

use crate::bot::state::BotState;

/// Whether the bot is autonomous — it has no group leader above it. A self-led bot group has one
/// autonomous leader and followers with that leader's guid, while a self-botting player still leads
/// itself.
#[must_use]
pub fn is_autonomous<W: World + 'static>(bot: &BotState<W>) -> bool {
    !matches!(bot.master_guid, Some(m) if m != bot.handle)
}

/// The target this bot should be fighting THIS tick, or `None` if it should not be in combat.
///
/// Priority: (1) DEFEND SELF — fight back against whatever is hitting the bot; (2) DEFEND THE GROUP —
/// peel a mob off a groupmate under attack; then, if nothing is on the bot or its group, engagement is
/// DIRECTED-only: an autonomous bot returns `None` (no proactive pull — it drops to the World FSM's
/// ambient behaviour), a follower assists the leader's current target.
///
/// Commitment (anti-thrash): the defend branches STAY on the target they are already engaging while it
/// is still valid, rather than re-picking the nearest candidate every tick, so the bot commits to a
/// kill instead of flip-flopping between two mobs a yard apart.
#[must_use]
pub fn acquire_engage_target<W: World + 'static>(bot: &BotState<W>) -> Option<UnitHandle> {
    decide_engage_target(bot).0
}

/// Which branch of the engagement policy decided this tick — the "why" of the bot's focus (design
/// D32), carried into the decision trace and the "why" line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngageWhy {
    /// A player's order (`attack` / `pull` / RTSC) owns the focus.
    Commanded,
    /// The bot is dead.
    Dead,
    /// Passive (mode or reactivity): it never self-acquires.
    Passive,
    /// Fighting back against what is hitting it.
    DefendSelf,
    /// Peeling a mob off a groupmate.
    DefendGroup,
    /// Autonomous with nothing on it or its group: no fight of its own.
    AutonomousIdle,
    /// The master is not in combat: its selection is not a kill order.
    MasterNotFighting,
    /// Assisting the master's target.
    AssistMaster,
    /// The master fights something this bot cannot attack.
    MasterTargetUnattackable,
    /// Its own pull: the mob it picked to fight while questing or grinding.
    OwnPull,
    /// An `order assist|protect <name>`: that groupmate's fight.
    CombatOrder,
    /// An enemy player: one coming at the bot, or any in reach inside a battleground.
    EnemyPlayer,
}

impl EngageWhy {
    /// The branch as a phrase.
    #[must_use]
    pub const fn phrase(self) -> &'static str {
        match self {
            Self::Commanded => "a player's order owns the target",
            Self::Dead => "dead",
            Self::Passive => "passive — never self-acquires",
            Self::DefendSelf => "defending itself",
            Self::DefendGroup => "defending a groupmate",
            Self::AutonomousIdle => "nothing threatens it or its group",
            Self::MasterNotFighting => "master not in combat",
            Self::AssistMaster => "assisting the master's target",
            Self::MasterTargetUnattackable => "master's target not attackable",
            Self::OwnPull => "its own pull",
            Self::CombatOrder => "following its combat order",
            Self::EnemyPlayer => "fighting an enemy player",
        }
    }
}

/// [`acquire_engage_target`] together with the branch that decided it ([`EngageWhy`]).
#[must_use]
pub fn decide_engage_target<W: World + 'static>(
    bot: &BotState<W>,
) -> (Option<UnitHandle>, EngageWhy) {
    use crate::bot::settings::{BehaviorMode, Reactivity};
    if !bot.self_is_alive() {
        return (None, EngageWhy::Dead);
    }
    // PASSIVE MEANS PASSIVE. The bot never self-acquires anything; only an explicit order engages,
    // and orders take the `command_owns_focus` path in `apply` before this ever runs.
    //
    // BOTH passives count. The bare `passive` command sets `BehaviorMode::Passive` while
    // `react passive` sets `Reactivity::Passive` — the combat tree's disengage arm has always
    // checked both, so this must too, or the mode the players actually type stays unhonoured here.
    //
    // This gate was missing entirely — the policy seeded `focus_target` with no regard for
    // reactivity. That focus then satisfies the combat tree's `HasFocusTarget` arm, which opens the
    // whole combat wrapper *around* `Bt::ShouldEngage` (the node that does implement the
    // Passive/Defensive/Aggressive rules), and `targeting_subtree`'s focus arm is documented "always
    // runs". Net effect: a bot told to go passive fought anyway and could not be stood down — the
    // reactivity semantics lived in the tree while the layer that decides the target ignored them.
    if bot.settings.reactivity == Reactivity::Passive || bot.settings.mode == BehaviorMode::Passive
    {
        return (None, EngageWhy::Passive);
    }
    let current = bot.settings.focus_target.filter(|&c| c != 0);

    // 1. Defend (both modes): the units already attacking the bot. A bot being hit MUST fight back,
    //    even if the attacker is momentarily awkward to reach (ranged classes shoot; melee close in).
    // An "attacker" no one in the group is fighting (it is not in combat and is not hitting this
    // bot) is one the coordinator would hold the bot off anyway as "not pulled yet". Picking it here
    // parked the whole party: every bot took it as its target, held off it, and never reached the
    // master's real fight below. Live in Scarlet Monastery after a wipe and `.revive`: four bots
    // "Holding off Scarlet Tracking Hound — waiting for the pull" while their master fought a
    // Scarlet Soldier alone, until each was ordered `attack`.
    let attackers: Vec<UnitHandle> = bot
        .attackers
        .iter()
        .copied()
        .filter(|&a| !held_unpulled(bot, a))
        .collect();
    if !attackers.is_empty() {
        // Stay on the attacker we're already fighting if it is still attacking us (don't switch
        // targets mid-swing just because another attacker crept closer); else the nearest attacker
        // that is NOT inside its stall blacklist — `abandon_if_stalled` runs just before this, and
        // re-picking the attacker it has only now given up on (unreachable on a ledge, a stale
        // handle) undid the abandon the same tick, so the bot never moved on to the attacker it CAN
        // hit. Only when every attacker is blacklisted does the bot fight a blacklisted one anyway:
        // a mob actively hitting the bot must be fought back, or it refuses to swing at the very mob
        // killing it and dies where it stands (the "fought a low mob, didn't hit back, died" report).
        //
        // "Already fighting" is first the unit the bot has selected and swings at — a tank's
        // `tank assist` moves it onto an add without touching the policy's focus, and re-seeding the
        // old focus over it would drag the tank straight back off the add it just took (upstream
        // keeps the "current target" the tank assist chose) — then the focus it last seeded.
        let selected = Some(bot.self_current_target()).filter(|&t| t != 0);
        if let Some(c) = selected
            .into_iter()
            .chain(current)
            .find(|c| attackers.contains(c) && bot.interface.unit_is_alive(*c))
        {
            return (Some(c), EngageWhy::DefendSelf);
        }
        let pick = nearest(bot, attackers.iter().copied(), false, true)
            .or_else(|| nearest(bot, attackers.iter().copied(), false, false));
        return (pick, EngageWhy::DefendSelf);
    }

    // 1b. A named combat order (`order assist|protect <name>`) picks the fight before the general
    //     group defence and the master assist. upstream: `CombatOrderTargetValue::FindTarget`,
    //     consulted first by the target values.
    if let Some(order) = combat_order_target(bot) {
        return (Some(order), EngageWhy::CombatOrder);
    }

    // 1c. PvP (the default-on `pvp` strategy): an enemy player. A player's spell hit puts nothing on
    //     the bot's attacker list (only swings and creature threat do), so a caster nuking the bot
    //     left it with nothing to engage: the Combat FSM never opened and the battleground tree, gated
    //     out of combat, stood it still while it died. upstream: `AttackEnemyPlayersStrategy` →
    //     `EnemyPlayerValue`, fired at emergency priority.
    if bot
        .settings
        .strategies
        .has_any(crate::bot::settings::StrategyFlags::PVP)
        && let Some(enemy) = enemy_player_target(bot, current)
    {
        return (Some(enemy), EngageWhy::EnemyPlayer);
    }

    // 2. Defend the group (BOTH modes): a mob attacking any groupmate — not just the bot itself,
    //    handled above — is engaged before the bot pursues its own grind/quest or the master's target,
    //    so a party bot peels for its healer/casters. This must run for autonomous bot-only parties
    //    too (the common living-world case), not only human-led groups, or a bot watches its fellow
    //    get beaten and does nothing. Cheap-gated on `group_state` (the cached in-group flag, refreshed
    //    each tick) so solo bots — the overwhelming majority — skip the group-roster read entirely.
    //    Sticky inside `group_defense_target`: keep the mob we're already peeling while it still
    //    threatens a groupmate, else the nearest such mob.
    if bot.group_state.is_some()
        && let Some(defend) = group_defense_target(bot, current)
    {
        return (Some(defend), EngageWhy::DefendGroup);
    }

    // 3. The mob the bot itself chose to fight out of combat (a quest objective, a grind pull): it
    //    stays the focus until it dies, stalls (`abandon_if_stalled`) or leaves sight.
    if let Some(own) = own_attack_target(bot) {
        return (Some(own), EngageWhy::OwnPull);
    }

    // 4. Nothing threatens the bot or its group. Engagement is DIRECTED-only from here — the bot no
    //    longer PROACTIVELY pulls (self-selects a grind / quest mob that isn't attacking anyone).
    if is_autonomous(bot) {
        // Autonomous → do nothing. Drop to the World FSM's ambient follow / travel; the bot wages no
        // war of its own on the wildlife. Reactive self / group defence was already handled above, and
        // a player-issued `.attack` / `.pull` order takes the `command_owns_focus` path in `apply`.
        return (None, EngageWhy::AutonomousIdle);
    }
    // Following a leader (group defence already handled above): ASSIST the leader's current
    // target when it is attackable. No stickiness — the master's target IS the anchor, so the bot
    // switches with the master rather than clinging to a mob the master moved off. This is a party bot
    // joining its master's fight, the assist path a bot could not reach from inside the combat FSM
    // without a target yet.
    let Some(master) = bot.master_guid else {
        return (None, EngageWhy::AutonomousIdle);
    };
    // ASSIST a fight — don't mind-read a click. Only join what the master is ACTUALLY engaged in:
    // merely SELECTING a unit must never send the party at it. Without this the bots attacked
    // everything the master targeted — inspecting a mob, clicking a quest giver or a passing critter
    // pulled the whole group, because the assist arm keyed off `unit_current_target(master)` alone.
    // The master being in combat is what distinguishes "this is my target, kill it" from "I am just
    // looking at this". A deliberate pull is still one word away: `attack` / `pull` set a
    // `forced_intention`, which is authoritative and never reaches this path.
    if !bot.interface.unit_in_combat(master) {
        return (None, EngageWhy::MasterNotFighting);
    }
    // In a battleground the master's fight is only this bot's while the master is in sight: a bot
    // holding the far node must not drop it to run across the map to whatever the master hits
    // (every follower doing so piled the whole team on one spot). Its own objective tree moves it.
    if bot.interface.is_in_battleground()
        && bot.interface.unit_distance(master) > crate::config::get().sight_distance
    {
        return (None, EngageWhy::MasterNotFighting);
    }
    let mt = bot.interface.unit_current_target(master);
    if mt != 0 && bot.interface.can_attack(mt) {
        (Some(mt), EngageWhy::AssistMaster)
    } else {
        (None, EngageWhy::MasterTargetUnattackable)
    }
}

/// The mob the bot picked to fight in its World tree ([`crate::engine::context::TickContext::engage`]
/// records it as `EngageTargetHandle`), while it is still worth the fight: alive, attackable (not
/// evading), not inside its stall blacklist and within sight. `None` otherwise — and then
/// [`apply`] forgets it, so a mob that evaded home or was left behind is never fought again.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/AttackersValue.cpp
/// `AttackersValue::InCombat` (the bot's own "attack target" / "pull target" counts as a fight it
/// is in) + `ChooseTargetActions.cpp` `SelectNewTargetAction::Execute` (the "attack target" is
/// cleared once it is no longer among the bot's possible targets).
fn own_attack_target<W: World + 'static>(bot: &BotState<W>) -> Option<UnitHandle> {
    use crate::engine::blackboard::Key;
    let target = bot
        .blackboard
        .get_u64(Key::EngageTargetHandle)
        .filter(|&t| t != 0)?;
    let sight = crate::config::get().nearby_scan_range;
    (bot.interface.unit_is_alive(target)
        && bot.interface.can_attack(target)
        && !is_blacklisted(bot, target)
        && bot.interface.unit_distance(target) <= sight)
        .then_some(target)
}

/// A nearby mob currently attacking one of the bot's group members (its `unit_current_target` is a
/// live groupmate), for grouped-mode group defence. Prefers the `current` focus when it still
/// qualifies (don't switch mid-peel), else the nearest qualifying mob. `None` when no groupmate is
/// under attack by anything the bot can reach — the caller then falls back to master-assist.
/// The target a named combat order names, if it names one now. `assist`: the member's target while
/// the member is in combat; `protect`: the lowest-health live mob attacking the member. upstream:
/// `CombatOrderTargetValue::FindTarget` (its non-lowest-threat form; crowd-controlled mobs skipped).
fn combat_order_target<W: World + 'static>(bot: &BotState<W>) -> Option<UnitHandle> {
    let order = bot.settings.combat_order?;
    let member = order.member;
    if member == bot.handle
        || !bot.interface.unit_is_alive(member)
        || !bot.interface.bot_group_members().contains(&member)
    {
        return None;
    }
    let sight = crate::config::get().sight_distance;
    let usable = |mob: UnitHandle| {
        mob != 0
            && bot.interface.unit_is_alive(mob)
            && bot.interface.can_attack(mob)
            && bot.interface.unit_distance(mob) <= sight
    };
    if !order.protect {
        if !bot.interface.unit_in_combat(member) {
            return None;
        }
        return Some(bot.interface.unit_current_target(member)).filter(|&t| usable(t));
    }
    let is_cc_target = |mob: UnitHandle| {
        bot.group_state.as_ref().is_some_and(|gh| {
            gh.state()
                .try_read()
                .is_some_and(|gs| gs.coordination.is_cc_target(mob))
        })
    };
    bot.nearby_units
        .iter()
        .copied()
        .filter(|&mob| {
            usable(mob) && bot.interface.unit_current_target(mob) == member && !is_cc_target(mob)
        })
        .min_by_key(|&mob| bot.interface.unit_health(mob))
}

fn group_defense_target<W: World + 'static>(
    bot: &BotState<W>,
    current: Option<UnitHandle>,
) -> Option<UnitHandle> {
    let members = bot.interface.bot_group_members();
    if members.is_empty() {
        return None;
    }
    // A mob threatens the group when it is attackable and its victim is a live group member other
    // than this bot (the bot's own attackers were already handled by the defend branch above) —
    // a real fight, not a mob that merely stands near a groupmate — and that groupmate is within
    // sight of the bot: a member fighting on the far side of the zone is not this bot's fight.
    // upstream: `AttackersValue::AddTargetsOf(Group*)` (members within `sightDistance`, 2D) +
    // `AttackersValue::InCombat` (the target's victim / threat is the member).
    let member_range = crate::config::get().sight_distance;
    let threatens_group = |mob: UnitHandle| -> bool {
        if mob == 0
            || !bot.interface.unit_is_alive(mob)
            || !bot.interface.can_attack(mob)
            || held_unpulled(bot, mob)
        {
            return false;
        }
        let tgt = bot.interface.unit_current_target(mob);
        tgt != 0
            && tgt != bot.handle
            && bot.interface.unit_is_alive(tgt)
            && members.contains(&tgt)
            && bot.interface.unit_distance(tgt) <= member_range
    };
    // Stick to the mob we're already peeling while it still threatens a groupmate and isn't
    // blacklisted — but only while it is still a mob *around us*, which is what this function
    // promises and what the fresh pick below is bounded by (`bot.nearby_units`).
    //
    // Without the range bound this arm had no bound at all: alive + attackable + still hitting a
    // groupmate. So it survived the bot being moved away from the fight — any teleport does that
    // (the random-bot manager's old relocation timer did it seconds apart under the soak
    // settings, which is where it was seen). The peel target stayed selected, the combat FSM stayed
    // engaged, and the bot walked the whole way back. The live symptom was
    // `MOVE: CloseToTarget(30) cur=3176.1y -> chase` — a bot chasing a mob three kilometres away.
    // `abandon_if_stalled` could not rescue it either: a bot closing a 3 km gap is making progress
    // by every measure it has.
    //
    // The check is a live `unit_distance` rather than `nearby_units.contains`, for two reasons: the
    // nearby scan is refreshed on a throttle (so membership lags reality by up to a tick), and an
    // absent unit — one that despawned, or one on a map this bot no longer stands on — reads
    // `f32::MAX` here and is dropped outright. A target on another map can never remain a chase
    // target.
    let sight = crate::config::get().nearby_scan_range;
    if let Some(c) = current
        && !is_blacklisted(bot, c)
        && bot.interface.unit_distance(c) <= sight
        && threatens_group(c)
        && within_leash(bot, c)
    {
        return Some(c);
    }
    let candidates = bot
        .nearby_units
        .iter()
        .copied()
        .filter(|&u| threatens_group(u) && within_leash(bot, u));
    nearest(bot, candidates, false, true)
}

/// Whether the coordinator holds this bot off `mob` because nobody in the group is fighting it
/// yet (design D14) — such a mob is no threat to defend against, and taking it as the engage
/// target only parks the bot in front of it.
/// The enemy player the bot should fight, if any: inside a battleground every live enemy player
/// within reach counts (it is a war zone: upstream's `EnemyPlayerValue` picks among them all);
/// elsewhere only one that has the bot selected and is in combat (coming at the bot). Sticky on the
/// player already engaged; else an enemy flag carrier, then the nearest. upstream:
/// `EnemyPlayerValue::Calculate`.
fn enemy_player_target<W: World + 'static>(
    bot: &BotState<W>,
    current: Option<UnitHandle>,
) -> Option<UnitHandle> {
    /// How close an enemy player must be. upstream: `sPlayerbotAIConfig.sightDistance` for the
    /// enemy-player scan, kept to the 40 yards the BT's PvP leaf uses.
    const PVP_RANGE: f32 = 40.0;
    /// WSG flag auras an enemy carrier holds (Horde bots hunt 23333, Alliance bots 23335).
    const FLAG_HELD_BY_ALLIANCE: u32 = 23333;
    const FLAG_HELD_BY_HORDE: u32 = 23335;
    let in_bg = bot.interface.is_in_battleground();
    let enemies: Vec<UnitHandle> = bot
        .nearby_units
        .iter()
        .copied()
        .filter(|&u| {
            u != 0
                && u != bot.handle
                && bot.interface.unit_kind(u) == 1
                && bot.interface.unit_is_alive(u)
                && bot.interface.can_attack(u)
                && bot.interface.unit_distance(u) <= PVP_RANGE
                && (in_bg
                    || (bot.interface.unit_current_target(u) == bot.handle
                        && bot.interface.unit_in_combat(u)))
        })
        .collect();
    if enemies.is_empty() {
        return None;
    }
    if let Some(c) = current.filter(|c| enemies.contains(c)) {
        return Some(c);
    }
    // One already on the bot comes first: fight back before picking a fight elsewhere.
    let on_me = enemies
        .iter()
        .copied()
        .filter(|&u| bot.interface.unit_current_target(u) == bot.handle);
    if let Some(back) = nearest(bot, on_me, false, false) {
        return Some(back);
    }
    let flag = if bot.interface.unit_team(bot.handle) == 1 {
        FLAG_HELD_BY_ALLIANCE
    } else {
        FLAG_HELD_BY_HORDE
    };
    if let Some(&carrier) = enemies
        .iter()
        .find(|&&u| bot.interface.has_aura(u, playerbot_world::SpellId(flag)))
    {
        return Some(carrier);
    }
    nearest(bot, enemies.into_iter(), false, false)
}

fn held_unpulled<W: World + 'static>(bot: &BotState<W>, mob: UnitHandle) -> bool {
    crate::bot::coordination::attack_block(&bot.settings, bot.handle, &bot.interface, mob)
        == Some(crate::bot::coordination::AttackBlock::Unpulled)
}

/// Whether `mob` is a fight this bot may take on for its group without leaving it: for a bot that
/// follows a master, the mob must stand within the combat leash (`max_combat_range`) of that
/// master — the same leash `Bt::CombatLeash` pulls a strayed bot back inside — so a peel never sends
/// the bot chasing a mob across the instance. A bot with no master of its own (solo, the leader)
/// is not leashed. upstream: `CanFreeMoveValue::CanFreeTarget` — targets outside the free-move range
/// around the follow target are not picked.
fn within_leash<W: World + 'static>(bot: &BotState<W>, mob: UnitHandle) -> bool {
    let Some(master) = bot.master_guid.filter(|&m| m != 0 && m != bot.handle) else {
        return true;
    };
    let mp = bot.interface.unit_position(master);
    let tp = bot.interface.unit_position(mob);
    (mp.x - tp.x).hypot(mp.y - tp.y) <= bot.settings.max_combat_range
}

/// Whether a maintenance need is pressing enough to break off proactive grinding and head to town —
/// the same hard triggers the travel planner's need table (`travel::planner::evaluate_needs`) uses:
/// full bags, or gear at/below the repair thresholds. Defence (fighting back when attacked) is
/// unaffected — this only gates picking up NEW grind pulls. Also consulted by `bot::purpose` to flip
/// a bot's out-of-combat purpose to `Town`.
///
/// Failing gear counts only while the bot can pay for a repair ([`can_repair`]): a broke bot with
/// broken gear held `Town` for good, since the visit's business (the repair) could never be done.
/// The live 4-hour count on Dec 2: 302 of 801 bots under a repair threshold with a median of 40
/// copper, 84 of them parked in capitals, and 49 bots in all gaining any XP.
pub(crate) fn has_pressing_town_need<W: World + 'static>(bot: &BotState<W>) -> bool {
    (bot.interface.bot_bag_space_pct() > 80
        && (bot.interface.has_sellable_items()
            || crate::behaviours::maintenance::cash_out::cash_out_bag_value(&bot.interface) > 0))
        || (gear_failing(&bot.interface)
            && can_repair(&bot.interface, &bot.blackboard, bot.server_time_ms))
        || ammo_trip_due(bot)
}

/// [`crate::engine::bt::ammo_trip_due`] for the bot: out of ammo, with the money for it once the
/// repair is paid.
pub(crate) fn ammo_trip_due<W: World + 'static>(bot: &BotState<W>) -> bool {
    crate::engine::bt::ammo_trip_due(
        &bot.interface,
        &bot.blackboard,
        bot.self_class_id(),
        bot.self_level(),
        bot.server_time_ms,
    )
}

/// Whether the bot's gear is failing: broadly worn (under 25%) or one item nearly broken (under
/// 10%). The repair hard triggers of `travel::planner::evaluate_needs`.
pub(crate) fn gear_failing<W: World + ?Sized>(world: &W) -> bool {
    world.get_durability_pct() < 0.25 || world.bot_lowest_item_durability_pct() < 10
}

/// Whether the bot is broke with broken gear: an equipped piece at zero durability and no repair it
/// can pay for (or none worth the trip, [`can_repair`]). Silvermoon's no-freebies recovery state.
pub(crate) fn broke_with_broken_gear<W: World + ?Sized>(
    world: &W,
    bb: &crate::engine::blackboard::Blackboard,
    now_ms: u64,
) -> bool {
    world.bot_lowest_item_durability_pct() == 0 && !can_repair(world, bb, now_ms)
}

/// How long (ms) a repair visit that left the gear damaged holds off the next repair trip.
/// upstream: `RepairOnCooldown` (`30 * MINUTE`).
pub(crate) const REPAIR_VISIT_COOLDOWN_MS: u64 = 30 * 60 * 1_000;
/// Money (copper) beyond what the last short visit left it with that makes a new trip worth it
/// during the cooldown. upstream: `RepairOnCooldown` (`money < it->second.money + 500`).
pub(crate) const REPAIR_VISIT_MONEY_GAIN: u32 = 500;

/// Whether a repair trip can do anything: the bot has money, and it hasn't just left a repairer
/// short of money (in the last half hour, without having earned 5 silver since). Asked only about
/// failing gear, so a visit in the last half hour that left it failing was a short one. A trip that can't
/// pay is a walk to town and back for nothing, or — held as town business — a visit that never
/// ends. upstream: greenbots `RequestGoalAction` (`"should repair" && "can repair"`: Taxes, level
/// 28 with 43 copper, walked between Razor Hill's repairers for an hour) and
/// `silvermoon::RepairOnCooldown` (Grashnak, 1 silver, five repairers in 15 minutes).
pub(crate) fn can_repair<W: World + ?Sized>(
    world: &W,
    bb: &crate::engine::blackboard::Blackboard,
    now_ms: u64,
) -> bool {
    use crate::engine::blackboard::Key;
    let money = world.bot_get_money();
    if !can_pay_repair_bill(world) {
        return false;
    }
    // No repairer it can use in reach (the travel chooser's finding, `Key::ServiceFutileUntilMs`):
    // held as town business, that kept broke bots standing in town for good after #34 (18 of the 43
    // sampled town bots carried the mark).
    if bb
        .get_u64(Key::ServiceFutileUntilMs)
        .is_some_and(|until| now_ms < until)
    {
        return false;
    }
    let cooling = bb
        .get_u64(Key::RepairVisitMs)
        .is_some_and(|at| now_ms.saturating_sub(at) < REPAIR_VISIT_COOLDOWN_MS)
        && money
            < bb.get_u32(Key::RepairVisitMoney)
                .unwrap_or(0)
                .saturating_add(REPAIR_VISIT_MONEY_GAIN);
    !cooling
}

/// Whether a repairer visit would mend anything: the bot's money covers at least its cheapest
/// single repair. The repairer mends item by item, weapon first, while the money lasts
/// (`bot_repair_all`), so a bot that can pay for one piece is worth the walk. Less is not: 19
/// copper against three broken pieces mends nothing, and every trip after the cooldown was
/// another walk for nothing (Chino, Dec 5). Asking for the whole bill instead left bots with
/// every piece at 0 and a bill of several gold never repairing at all, held seven levels down by
/// the broken-gear recovery where nothing paid enough to clear it (Nongu, level 44, 68 copper,
/// Loch Modan's Tunnel Rats, S, 2026-12-05). The repair-visit cooldown in [`can_repair`] keeps a
/// bot that mended part of its gear from walking back before it has earned more. A host that
/// can't price a repair (0) falls back to "has any money".
pub(crate) fn can_pay_repair_bill<W: World + ?Sized>(world: &W) -> bool {
    let money = world.bot_get_money();
    let least = match world.bot_cheapest_repair() {
        0 => world.bot_repair_bill(),
        cheapest => cheapest,
    };
    money > 0 && money >= least
}

/// Whether `handle` was recently abandoned as a stalled/unreachable target and is still inside its
/// blacklist cooldown — so the bot re-engages something else instead of instantly re-locking onto the
/// target it just gave up on. Set by [`abandon_if_stalled`].
fn is_blacklisted<W: World + 'static>(bot: &BotState<W>, handle: UnitHandle) -> bool {
    use crate::engine::blackboard::Key;
    matches!(bot.blackboard.get_u64(Key::BadTargetHandle), Some(h) if h == handle)
        && bot.server_time_ms < bot.blackboard.get_u64(Key::BadTargetUntilMs).unwrap_or(0)
}

/// The nearest live, attackable unit among `candidates` (by bot-relative distance). When
/// `require_reachable` is set, a candidate the bot cannot pathfind to is skipped — used for proactive
/// grind picks so the bot never locks onto a mob it can't walk to (caged / across a chasm). When
/// `skip_blacklisted` is set, a target inside its stall blacklist cooldown is skipped — used for
/// proactive picks so the bot doesn't instantly re-lock a mob it just abandoned as unreachable. SELF-
/// DEFENCE passes `false`: a mob actively hitting the bot must be fought back even if it was recently
/// blacklisted, or the bot stands there and dies without swinging (the "doesn't hit back" death).
fn nearest<W: World + 'static>(
    bot: &BotState<W>,
    candidates: impl Iterator<Item = UnitHandle>,
    require_reachable: bool,
    skip_blacklisted: bool,
) -> Option<UnitHandle> {
    let mut best: Option<(UnitHandle, f32)> = None;
    for u in candidates {
        if u == 0
            || !bot.interface.unit_is_alive(u)
            || !bot.interface.can_attack(u)
            || (skip_blacklisted && is_blacklisted(bot, u))
        {
            continue;
        }
        if require_reachable {
            let p = bot.interface.unit_position(u);
            if !bot.interface.can_pathfind_to(p.x, p.y, p.z) {
                continue;
            }
        }
        let d = bot.interface.unit_distance(u);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((u, d));
        }
    }
    best.map(|(u, _)| u)
}

/// Whether an explicit command or RTSC directive currently owns the bot's focus. Commands
/// (`.attack` / `.pull` / `attack-rti`) and RTSC moves set a `forced_intention`; while one is active
/// it is authoritative and the policy must not override the target the player chose.
fn command_owns_focus<W: World + 'static>(bot: &BotState<W>) -> bool {
    bot.bdi.forced_intention.is_some()
}

/// Seconds-scale window (ms) with no combat progress on the current target before it is abandoned.
const STALL_MS: u64 = 5_000;
/// How long (ms) a stalled/abandoned target is skipped before the bot may re-try it.
const STALL_BLACKLIST_MS: u64 = 8_000;

/// The minimal, progress-based anti-wedge: if the bot has made no headway on its current target for
/// [`STALL_MS`] — the target's health isn't dropping AND the bot isn't closing on it or casting — the
/// target is unreachable / unkillable (a frozen melee on a mob it can't hit, or a stale handle). Drop
/// it and briefly blacklist it so the bot engages something reachable or moves on. This is the
/// legitimate kernel of the removed watchdogs, without their stale-state churn.
///
/// Deliberately does NOT count `in_combat` as progress: that is now a 15s OOC-timer flag (workstream
/// A), so it reads "busy" long after the bot stopped making headway — the exact trap the old
/// `anti_deadlock_watchdog` fell into.
fn abandon_if_stalled<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::engine::blackboard::{Key, Value};
    let now = bot.server_time_ms;
    let Some(target) = bot.settings.focus_target else {
        clear_progress_trackers(bot);
        return;
    };
    // Reset the trackers when the target changes so we never compare a new target against the old
    // one's health/distance.
    let tracked = bot.blackboard.get_u64(Key::FocusTrackedHandle);
    let first = tracked != Some(target);
    if first {
        bot.blackboard
            .set(Key::FocusTrackedHandle, Value::U64(target));
        bot.blackboard.clear(Key::FocusTargetHp);
        bot.blackboard.clear(Key::FocusMinDistSq);
        bot.blackboard.set(Key::FocusProgressMs, Value::U64(now));
    }

    let hp = bot.interface.unit_health(target);
    let tp = bot.interface.unit_position(target);
    let me = bot.self_pos();
    let dist_sq = (tp.x - me.x).powi(2) + (tp.y - me.y).powi(2);
    let hp_dropped = matches!(bot.blackboard.get_u32(Key::FocusTargetHp), Some(p) if hp < p);
    // Genuinely closing on it: >~2yd nearer than the closest we'd previously reached.
    let closing =
        matches!(bot.blackboard.get_f32(Key::FocusMinDistSq), Some(m) if dist_sq + 4.0 < m);
    let acting = bot.self_is_casting() || bot.self_is_channeling();
    if hp_dropped || closing || acting {
        bot.blackboard.set(Key::FocusProgressMs, Value::U64(now));
    }
    bot.blackboard.set(Key::FocusTargetHp, Value::U32(hp));
    if bot
        .blackboard
        .get_f32(Key::FocusMinDistSq)
        .is_none_or(|m| dist_sq < m)
    {
        bot.blackboard.set(Key::FocusMinDistSq, Value::F32(dist_sq));
    }

    let last = bot.blackboard.get_u64(Key::FocusProgressMs).unwrap_or(now);
    if now.saturating_sub(last) > STALL_MS {
        bot.settings.focus_target = None;
        bot.blackboard.set(Key::BadTargetHandle, Value::U64(target));
        bot.blackboard.set(
            Key::BadTargetUntilMs,
            Value::U64(now.saturating_add(STALL_BLACKLIST_MS)),
        );
        clear_progress_trackers(bot);
    }
}

/// Clear the per-target progress trackers (between engagements / after abandonment).
fn clear_progress_trackers<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::engine::blackboard::Key;
    bot.blackboard.clear(Key::FocusProgressMs);
    bot.blackboard.clear(Key::FocusMinDistSq);
    bot.blackboard.clear(Key::FocusTargetHp);
    bot.blackboard.clear(Key::FocusTrackedHandle);
}

/// Apply the policy for this tick: abandon a stalled target, then seed the engagement target so the
/// FSM + trees execute it. Replaces the BDI desire-scoring, GOAP planning, and the anti-wedge
/// watchdogs with one direct decision plus a minimal progress-based safety net.
pub fn apply<W: World + 'static>(bot: &mut BotState<W>) {
    // Whether this tick's focus is an order (it outranks the targeting priority) or the policy's own
    // pick (the fallback beneath raid marks / tank pickup / DPS assist) — see `focus_commanded`.
    bot.settings.focus_commanded = command_owns_focus(bot);
    if command_owns_focus(bot) {
        // A player-issued attack/pull/RTSC order owns the target; only clear it once it is no longer
        // attackable (dead / evading / crowd-controlled) so the bot doesn't hold a dead order.
        if let Some(f) = bot.settings.focus_target
            && !bot.interface.can_attack(f)
        {
            bot.settings.focus_target = None;
        }
        #[cfg(feature = "bot-debug")]
        {
            bot.why.engage = Some(EngageWhy::Commanded);
        }
        return;
    }
    // Drop a target we've made no progress on (unreachable / unkillable / stale) before re-acquiring,
    // so a wedged bot frees itself instead of standing forever (there is no watchdog behind this now).
    abandon_if_stalled(bot);
    // Forget an own pull that is no longer worth the fight (dead, evading, stalled, out of sight).
    if !bot.self_is_alive() || own_attack_target(bot).is_none() {
        bot.blackboard
            .clear(crate::engine::blackboard::Key::EngageTargetHandle);
    }
    // The policy owns the focus: engage what we should be fighting (skipping the just-blacklisted
    // target), or clear it (dropping the bot to the World FSM — follow / grind / travel).
    let (focus, why) = decide_engage_target(bot);
    bot.settings.focus_target = focus;
    // The branch feeds the "why" line and the decision trace — `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    {
        bot.why.engage = Some(why);
    }
    #[cfg(not(feature = "bot-debug"))]
    let _ = why;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec};
    use crate::engine::bt::Bt;
    use playerbot_world::{BotRole, MockUnit, MockWorld};

    fn trees() -> BotTrees<MockWorld> {
        BotTrees {
            combat: Bt::Noop,
            world: Bt::Noop,
            dead: Bt::Noop,
            maintenance: Bt::Noop,
        }
    }

    /// [`grouped_bot`] with the mob placed `mob_distance` yards away — for the range bound on the
    /// sticky peel arm, which is the only thing that reads a distance here.
    fn grouped_bot_at(mob_target: UnitHandle, mob_distance: f32) -> BotState<MockWorld> {
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let mob = MockUnit {
            is_alive: true,
            current_target: mob_target,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .self_snap(alive)
            .unit(2, alive)
            .unit(10, mob)
            .unit_distance(10, mob_distance)
            .nearby_hostile(vec![10])
            .build();
        world.set_group(&[2]);
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = Some(999);
        bot.refresh_group_membership();
        bot
    }

    /// A grouped bot (human master), self alive, one groupmate (handle 2), and one mob (handle 10).
    /// The mob's target and the nearby-hostile set are supplied by the caller.
    fn grouped_bot(mob_target: UnitHandle) -> BotState<MockWorld> {
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let mob = MockUnit {
            is_alive: true,
            current_target: mob_target,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .self_snap(alive)
            .unit(2, alive)
            .unit(10, mob)
            .nearby_hostile(vec![10])
            .build();
        world.set_group(&[2]);
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = Some(999); // a human master (≠ own handle) → grouped, not autonomous
        bot.nearby_units = vec![10];
        bot.refresh_group_membership(); // populate `group_state` so the in-group guard sees the party
        bot
    }

    /// The peel does not follow the bot across the map. The random-bot manager relocates idle bots
    /// on a timer, and the sticky arm of the group-defence pick had no range bound at all — so a
    /// bot moved away from the fight kept the mob selected and walked kilometres back to it. The
    /// live symptom was `MOVE: CloseToTarget(30) cur=3176.1y -> chase`.
    #[test]
    fn a_peel_target_left_behind_by_a_relocation_is_dropped() {
        // Arrange: mid-peel on mob 10, which is still hitting groupmate 2 — but the bot has been
        // moved 3 km away from it.
        let mut bot = grouped_bot_at(2, 3176.1);
        bot.settings.focus_target = Some(10);
        bot.nearby_units = Vec::new();

        // Act / Assert: nothing to fight from here, so the focus clears and the bot drops to the
        // World FSM instead of chasing across the continent.
        assert_eq!(acquire_engage_target(&bot), None);
    }

    /// …and the peel still sticks while the mob is in sight, or the bot would drop a groupmate the
    /// moment another candidate crept closer.
    #[test]
    fn a_peel_target_in_sight_is_still_stuck_to() {
        // Arrange: same peel, mob 10 a normal 12 yards away.
        let mut bot = grouped_bot_at(2, 12.0);
        bot.settings.focus_target = Some(10);
        bot.nearby_units = vec![10];

        // Act / Assert
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    #[test]
    fn grouped_bot_defends_a_groupmate_under_attack() {
        // Mob 10 is attacking groupmate 2; the bot itself has no attackers and the master has no
        // target — the bot must still peel the mob off its groupmate.
        let bot = grouped_bot(2);
        assert!(!is_autonomous(&bot), "human master ⇒ grouped");
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    #[test]
    fn autonomous_bot_only_party_defends_a_groupmate_under_attack() {
        // Same setup but with NO human master — a bot-only party (the living-world default). Group
        // defence must still fire: the bot peels mob 10 off its groupmate 2 rather than ignoring it
        // and wandering off to grind. This is the regression the S3 fix closes.
        let mut bot = grouped_bot(2);
        bot.master_guid = None; // bot-only party ⇒ autonomous
        assert!(is_autonomous(&bot), "no human master ⇒ autonomous");
        assert!(bot.group_state.is_some(), "still in a (bot-only) group");
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    /// A grouped bot whose human master (handle 999) is targeting mob 10. `master_in_combat` decides
    /// whether the master is actually fighting it or merely has it selected. Nothing threatens the
    /// bot or its groupmate, so master-assist is the only branch that can fire.
    fn bot_with_master_targeting_mob(master_in_combat: bool) -> BotState<MockWorld> {
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let mob = MockUnit {
            is_alive: true,
            ..MockUnit::default() // targets no one → no group-defence pull
        };
        let master = MockUnit {
            is_alive: true,
            in_combat: master_in_combat,
            current_target: 10,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .self_snap(alive)
            .unit(2, alive)
            .unit(10, mob)
            .unit(999, master)
            .nearby_hostile(vec![10])
            .build();
        world.set_group(&[2]);
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = Some(999);
        bot.nearby_units = vec![10];
        bot.refresh_group_membership();
        bot
    }

    #[test]
    fn a_merely_selected_master_target_is_not_assisted() {
        // The master has mob 10 SELECTED but is not fighting it (inspecting it, a quest giver, a
        // critter it clicked). The party must NOT pull it — the "bots attack everything I target"
        // report. Assist joins a fight; it does not mind-read a click.
        let bot = bot_with_master_targeting_mob(false);
        assert_eq!(acquire_engage_target(&bot), None);
    }

    #[test]
    fn a_master_actually_fighting_its_target_is_assisted() {
        // The same selection, but now the master is in combat with it — a real engagement, so the
        // grouped bot joins in. This is the behaviour the gate above must not break.
        let bot = bot_with_master_targeting_mob(true);
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    /// The reported bug: a party standing still while its master fought. A mob nobody was
    /// fighting (out of combat, hitting no one) still sat in the bots' attacker list and pointed
    /// at a groupmate; every bot took it as its target, the coordinator held them off it as "not
    /// pulled yet", and they never reached the master's real fight. That mob must not capture the
    /// target: the bot assists the master instead.
    #[test]
    fn an_unpulled_attacker_does_not_keep_the_bot_from_its_masters_fight() {
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        // Mob 10: not in combat, still pointing at groupmate 2.
        let idle = MockUnit {
            is_alive: true,
            current_target: 2,
            ..MockUnit::default()
        };
        // Mob 20: the master's fight.
        let fought = MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 999,
            ..MockUnit::default()
        };
        let master = MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 20,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .self_snap(alive)
            .unit(2, alive)
            .unit(10, idle)
            .unit(20, fought)
            .unit(999, master)
            .nearby_hostile(vec![10, 20])
            .build();
        world.set_group(&[2]);
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = Some(999);
        bot.nearby_units = vec![10, 20];
        bot.attackers = vec![10];
        bot.refresh_group_membership();
        bot.settings.coordinator.hold_pulls = true;
        assert_eq!(acquire_engage_target(&bot), Some(20));
        // Without the coordinator's hold the same mob is still fought (no regression for bots
        // outside a coordinated dungeon group).
        bot.settings.coordinator.hold_pulls = false;
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    #[test]
    fn a_combat_order_picks_the_named_groupmates_fight() {
        use crate::bot::settings::CombatOrder;
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let fighting = MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 12,
            ..MockUnit::default()
        };
        // Mobs 10 and 11 beat on groupmate 2 (11 is the weaker); mob 12 is groupmate 3's fight.
        let on_two = |health| MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 2,
            health,
            max_health: 1000,
            ..MockUnit::default()
        };
        let on_three = MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 3,
            health: 50,
            max_health: 1000,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .self_snap(alive)
            .unit(2, alive)
            .unit(3, fighting)
            .unit(10, on_two(500))
            .unit(11, on_two(100))
            .unit(12, on_three)
            .nearby_hostile(vec![10, 11, 12])
            .build();
        world.set_group(&[2, 3]);
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.nearby_units = vec![10, 11, 12];
        bot.refresh_group_membership();
        bot.settings.combat_order = Some(CombatOrder {
            protect: true,
            member: 2,
        });
        assert_eq!(
            decide_engage_target(&bot),
            (Some(11), EngageWhy::CombatOrder)
        );
        bot.settings.combat_order = Some(CombatOrder {
            protect: false,
            member: 3,
        });
        assert_eq!(
            decide_engage_target(&bot),
            (Some(12), EngageWhy::CombatOrder)
        );
    }

    #[test]
    fn an_enemy_player_nuking_the_bot_is_fought_back_and_any_is_fought_in_a_battleground() {
        use crate::bot::settings::StrategyFlags;
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        // Player 20 casts at the bot from range: no swing, so it is no "attacker". Player 21 is
        // merely near, busy with someone else.
        let nuker = MockUnit {
            is_alive: true,
            in_combat: true,
            current_target: 1,
            ..MockUnit::default()
        };
        let bystander = MockUnit {
            is_alive: true,
            current_target: 0,
            ..MockUnit::default()
        };
        let build = |with_nuker: bool| {
            let mut builder = MockWorld::builder().self_snap(alive).unit(21, bystander);
            if with_nuker {
                builder = builder.unit(20, nuker);
            }
            let world = builder
                .nearby_hostile(vec![20, 21])
                .build()
                .with_unit_kind(20, 1)
                .with_unit_kind(21, 1);
            let mut bot = BotState::new(
                1,
                world,
                PlayerClass::Warrior,
                PlayerSpec::WarriorArms,
                BotRole::DPS,
                trees(),
            );
            bot.nearby_units = if with_nuker { vec![20, 21] } else { vec![21] };
            let kind = crate::bot::settings::BotStateKind::Combat;
            let flags = bot.settings.strategies.get(kind) | StrategyFlags::PVP;
            bot.settings.strategies.set(kind, flags);
            bot
        };

        let bot = build(true);
        assert_eq!(
            decide_engage_target(&bot),
            (Some(20), EngageWhy::EnemyPlayer),
            "the nuker is fought back though it never swung"
        );

        let mut bot = build(false);
        assert_ne!(
            decide_engage_target(&bot).1,
            EngageWhy::EnemyPlayer,
            "outside a battleground a passing enemy player is left alone"
        );
        bot.interface.with_state(|s| s.in_battleground = true);
        assert_eq!(
            decide_engage_target(&bot),
            (Some(21), EngageWhy::EnemyPlayer),
            "inside a battleground every enemy player in reach is a fight"
        );
    }

    #[test]
    fn a_passive_bot_never_acquires_a_target_even_when_attacked() {
        // PASSIVE means passive. Mob 10 is actively attacking the bot, which would normally trip
        // self-defence — but a bot told to stand down must not self-acquire anything. Only an
        // explicit order engages, and orders bypass this function via `command_owns_focus`.
        let mut bot = bot_under_attack_by_mob10();
        assert_eq!(
            acquire_engage_target(&bot),
            Some(10),
            "sanity: defensive bot fights back"
        );
        bot.settings.reactivity = crate::bot::settings::Reactivity::Passive;
        assert_eq!(acquire_engage_target(&bot), None);
    }

    #[test]
    fn the_bare_passive_mode_is_honoured_too() {
        // Players type `passive` (and the addon's toggle sends it), which sets BehaviorMode::Passive
        // — NOT Reactivity::Passive (`react passive`). Gating only on reactivity left the mode people
        // actually use unhonoured, so those bots kept fighting.
        let mut bot = bot_under_attack_by_mob10();
        bot.settings.mode = crate::bot::settings::BehaviorMode::Passive;
        assert_eq!(acquire_engage_target(&bot), None);
    }

    #[test]
    fn a_defensive_bot_defends_its_master() {
        // DEFENSIVE must cover the master, not just the bot's own skin: a mob attacking the master is
        // peeled off it. (Handle 2 stands in for the master here — it is the groupmate under attack;
        // group defence keys off group membership, which the human master is part of.)
        let bot = grouped_bot(2);
        assert_eq!(
            bot.settings.reactivity,
            crate::bot::settings::Reactivity::Defensive,
            "defensive is the default"
        );
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    #[test]
    fn a_passive_grouped_bot_does_not_assist_its_master() {
        // Passive also outranks group play: even with the master genuinely in combat, a bot told to
        // stand down stays out of it.
        let mut bot = bot_with_master_targeting_mob(true);
        bot.settings.reactivity = crate::bot::settings::Reactivity::Passive;
        assert_eq!(acquire_engage_target(&bot), None);
    }

    #[test]
    fn grouped_bot_does_not_engage_a_mob_targeting_no_one() {
        // Same setup but the mob targets nobody in the group → no group-defense pull; with no master
        // target either, the bot picks nothing (drops to the World FSM to follow).
        let bot = grouped_bot(0);
        assert_eq!(acquire_engage_target(&bot), None);
    }

    /// An autonomous bot, alive, with mob 10 both attackable (nearby-hostile ⇒ `can_attack`) and
    /// actively attacking it. The caller decides the blacklist / focus state.
    fn bot_under_attack_by_mob10() -> BotState<MockWorld> {
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let mob = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let world = MockWorld::builder()
            .self_snap(alive)
            .unit(10, mob)
            .nearby_hostile(vec![10]) // makes `can_attack(10)` true in the mock
            .build();
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = None; // autonomous
        bot.nearby_units = vec![10];
        bot.attackers = vec![10];
        bot
    }

    /// Blacklist mob 10 (as a prior no-progress stall would) with a live cooldown.
    fn blacklist_mob10(bot: &mut BotState<MockWorld>) {
        use crate::engine::blackboard::{Key, Value};
        bot.server_time_ms = 1_000;
        bot.blackboard.set(Key::BadTargetHandle, Value::U64(10));
        bot.blackboard.set(Key::BadTargetUntilMs, Value::U64(9_999));
        assert!(
            is_blacklisted(bot, 10),
            "test setup: mob 10 should be blacklisted"
        );
    }

    #[test]
    fn self_defence_fights_back_against_a_blacklisted_attacker() {
        // A mob the bot recently abandoned as a stall is now actively hitting it. Self-defence must
        // re-engage it anyway — refusing to swing at the mob killing you is the "fought a low mob,
        // didn't hit back, died" bug. No current focus ⇒ the re-acquire (`nearest`) path.
        let mut bot = bot_under_attack_by_mob10();
        blacklist_mob10(&mut bot);
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    #[test]
    fn self_defence_keeps_a_blacklisted_current_attacker() {
        // Same, but the blacklisted mob is already the committed focus — the sticky branch must keep
        // it rather than dropping to `None` and standing there.
        let mut bot = bot_under_attack_by_mob10();
        blacklist_mob10(&mut bot);
        bot.settings.focus_target = Some(10);
        assert_eq!(acquire_engage_target(&bot), Some(10));
    }

    /// The abandon runs immediately before the re-pick: a stalled attacker it has just given up on
    /// must not be re-locked the same tick while another attacker is hitting the bot — the bot moves
    /// on to the one it can fight. (Before, the defend branch re-picked the stalled mob at once, so
    /// the abandon never took.)
    #[test]
    fn a_stalled_attacker_is_left_for_the_next_attacker_the_same_tick() {
        use crate::engine::blackboard::{Key, Value};
        // Arrange: two mobs hitting the bot; mob 10 is the focus and has shown no progress for 6 s.
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let world = MockWorld::builder()
            .self_snap(alive)
            .unit(10, alive)
            .unit(11, alive)
            .unit_distance(10, 3.0)
            .unit_distance(11, 6.0)
            .nearby_hostile(vec![10, 11])
            .build();
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = None;
        bot.nearby_units = vec![10, 11];
        bot.attackers = vec![10, 11];
        bot.settings.focus_target = Some(10);
        bot.server_time_ms = 20_000;
        bot.blackboard.set(Key::FocusTrackedHandle, Value::U64(10));
        bot.blackboard.set(Key::FocusProgressMs, Value::U64(14_000));
        bot.blackboard.set(Key::FocusTargetHp, Value::U32(0));
        bot.blackboard.set(Key::FocusMinDistSq, Value::F32(0.0));

        // Act
        apply(&mut bot);

        // Assert: mob 10 is blacklisted and the bot fights mob 11 instead.
        assert!(is_blacklisted(&bot, 10));
        assert_eq!(bot.settings.focus_target, Some(11));
    }

    /// The policy's pick is not an order; a player's `attack` is.
    #[test]
    fn only_a_forced_intention_marks_the_focus_commanded() {
        let mut bot = bot_under_attack_by_mob10();
        apply(&mut bot);
        assert_eq!(bot.settings.focus_target, Some(10));
        assert!(!bot.settings.focus_commanded, "the policy's own pick");

        bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::Desire {
            desire: crate::bdi::desires::DesireKind::KillTarget,
            target: Some(10),
        });
        apply(&mut bot);
        assert_eq!(bot.settings.focus_target, Some(10));
        assert!(bot.settings.focus_commanded, "a player's order");
    }

    #[test]
    fn autonomous_bot_does_not_proactively_pull_a_nearby_mob() {
        // A lone autonomous bot with a grindable hostile (default mock unit ⇒ attackable + in the
        // grind level band) right next to it, but NOTHING attacking the bot or a groupmate. Engagement
        // is directed-only now: the bot must NOT self-pull the mob — it returns `None` and drops to the
        // World FSM's ambient behaviour. This is the removed proactive PULL (it used to return Some(10)).
        let alive = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let mob = MockUnit {
            is_alive: true,
            ..MockUnit::default()
        };
        let world = MockWorld::builder()
            .self_snap(alive)
            .unit(10, mob)
            .nearby_hostile(vec![10]) // attackable, so it would have been a valid grind pick
            .build();
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.master_guid = None; // autonomous
        bot.nearby_units = vec![10]; // no attackers, no group
        assert!(is_autonomous(&bot), "no human master ⇒ autonomous");
        assert_eq!(
            acquire_engage_target(&bot),
            None,
            "autonomous bots must not proactively pull"
        );
    }

    /// upstream `AttackersValue::AddTargetsOf(Group*)`: only groupmates within sight distance of the
    /// bot are defended — a member fighting far away is not this bot's fight to run to.
    #[test]
    fn a_groupmate_fighting_out_of_sight_is_not_peeled_for() {
        let mut bot = grouped_bot(2);
        bot.interface
            .with_state(|s| s.unit_distance.insert(2, 200.0));
        assert_eq!(acquire_engage_target(&bot), None);
    }

    /// The peel stays inside the combat leash: a mob on a groupmate but beyond `max_combat_range`
    /// of the master is not chased.
    #[test]
    fn a_peel_beyond_the_leash_from_the_master_is_not_taken() {
        let mut bot = grouped_bot(2);
        let leash = bot.settings.max_combat_range;
        bot.interface.with_state(|s| {
            s.units.get_mut(&10).expect("the mob").pos.x = leash + 20.0;
        });
        assert_eq!(acquire_engage_target(&bot), None);
    }
}
