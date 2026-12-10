use crate::{
    bot::state::BotState,
    encounters::{EncounterEvent, coordinator},
    engine::{
        bt_nodes::BtNode,
        context::TickContext,
        macro_fsm::{ActiveFsm, WorldSub},
    },
};
/// Main tick logic — called from `playerbot_update`.
///
/// Sequence per tick:
///   1.  Refresh snapshot + group membership + LOD tier
///       1c. LOD tick-skip (Background/Dormant skip most ticks)
///   2.  Throttled refresh of nearby/attacker lists (LOD-gated)
///   3.  Zone-change check → create/destroy encounter FSM
///   4.  Process push events → update encounter FSM + blackboard
///       4.7 BDI belief update (every tick, ~80ns) + purpose + LOD to blackboard
///   5.  Determine `ActiveFsm` (Dead > Combat > World)
///   6.  Build `TickContext`, run BT tree
///   7.  Monitor, addon pushes, KTM, timers
use playerbot_world::World;

// Borrow-careful BT phase: destructures bot into independent field borrows to
// build TickContext, dispatches the FSM/encounter/maintenance trees, then
// applies the heal publish + monitor after the ctx borrows drop. The length is
// the inherent ctx orchestration — splitting further fights the borrow checker
// (ctx holds &mut borrows of bot's fields).
#[expect(clippy::too_many_lines)]
fn run_behavior_trees<W: World + 'static>(
    bot: &mut BotState<W>,
    now_ms: u64,
    elapsed_ms: u32,
    minimal: bool,
) {
    use playerbot_world::MoveClass;
    // 6. Build TickContext and run BT
    //
    // Destructure bot so the borrow checker sees each field independently.
    // This avoids the raw pointer cast that was previously needed.
    #[cfg(feature = "bot-debug")]
    let trace_enabled = bot.trace_enabled;
    #[cfg(feature = "bot-debug")]
    let engage_why = bot.why.engage;
    #[cfg(feature = "bot-debug")]
    let focus = bot.settings.focus_target;

    let BotState {
        ref attackers,
        ref nearby_units,
        ref mut interface,
        ref mut blackboard,
        ref mut timers,
        ref mut throttles,
        ref mut threat_log,
        ref mut hazards,
        ref group_state,
        master_guid,
        active_fsm,
        ref encounter,
        ref trees,
        handle: bot_handle,
        class,
        role,
        ref settings,
        ..
    } = *bot;

    let ctx_group = group_state
        .as_ref()
        .and_then(|handle| handle.state().try_read());

    // Check for encounter override before building TickContext.
    // The encounter's phase_bt() is dynamic (phase changes each tick).
    let enc_override = encounter.as_ref().and_then(|enc| enc.phase_bt(active_fsm));

    let mut ctx = TickContext {
        nearby: nearby_units,
        attackers,
        group_state: ctx_group.as_deref(),
        group_handle: group_state.as_ref(),
        interface,
        blackboard,
        timers,
        throttles,
        threat_log,
        hazards,
        server_time_ms: now_ms,
        elapsed_ms,
        minimal,
        bot_handle,
        master_guid,
        active_fsm,
        encounter: encounter.as_deref(),
        class,
        role,
        settings,
        #[cfg(feature = "bot-debug")]
        monitor_trace: if trace_enabled {
            Some(std::cell::RefCell::new(Vec::new()))
        } else {
            None
        },
        #[cfg(feature = "bot-debug")]
        decisions: trace_enabled.then(|| policy_root(engage_why, focus)),
        pending_target: std::cell::Cell::new(None),
        held_off: std::cell::Cell::new(None),
    };

    // FSM-based dispatch: primary tree + encounter overlay.
    //
    // The primary tree runs first (combat rotation, targeting, reactive
    // subtrees, follow, etc.). The encounter BT (if any) runs afterward
    // as a high-priority overlay — encounter-specific mechanics like
    // positioning overrides, flee-from-AoE, and zone-wide duties (rune
    // dousing, suppression devices). Running the encounter BT last
    // ensures its movement commands take precedence over the primary
    // tree's generic positioning.
    //
    // Each tree's movement requests carry a default class for the movement arbiter: the combat
    // tree's positioning is `Combat`, the world / dead / maintenance trees' errands are `Idle`, the
    // encounter overlay is `Coordinator`. Subtrees that know better (flee, follow, loot …) re-stamp
    // their own requests with `Bt::MoveClass`. Running the overlay after the primary tree no longer
    // decides precedence — the class does.
    let (primary, primary_class) = match active_fsm {
        ActiveFsm::Dead => (&trees.dead, MoveClass::Idle),
        ActiveFsm::Combat => (&trees.combat, MoveClass::Combat),
        ActiveFsm::World => (&trees.world, MoveClass::Idle),
    };
    let primary_root = match active_fsm {
        ActiveFsm::Dead => "Dead tree",
        ActiveFsm::Combat => "Combat tree",
        ActiveFsm::World => "World tree",
    };
    ctx.interface.movement_set_class(primary_class);
    let _ = tick_tree_root(&mut ctx, primary_root, primary);
    if let Some(ref enc_bt) = enc_override {
        ctx.interface.movement_set_class(MoveClass::Coordinator);
        let _ = tick_tree_root(&mut ctx, "Encounter overlay", enc_bt);
    }

    // Maintenance runs after primary in all states except Dead — and not during a pull, which does
    // nothing but pull (upstream `PullMultiplier` zeroes every other action, buffs included).
    if active_fsm != ActiveFsm::Dead && ctx.blackboard.pull.is_none() {
        ctx.interface.movement_set_class(MoveClass::Idle);
        let _ = tick_tree_root(&mut ctx, "Maintenance tree", &trees.maintenance);
    }
    ctx.interface.movement_set_class(MoveClass::Idle);

    // 6. BT_TRACE capture (`bot-debug` builds only): the repurposed disk-monitor data, drained for
    // the next inspection snapshot instead of flushed to a file. Collect from `ctx` (which borrows
    // `bot` fields) before dropping the borrows, then store onto `bot` below.
    #[cfg(feature = "bot-debug")]
    let traced_path = if trace_enabled {
        ctx.monitor_trace
            .as_ref()
            .map(|trace| trace.borrow().join(" > "))
    } else {
        None
    };
    #[cfg(feature = "bot-debug")]
    let traced_lines: Vec<String> = if trace_enabled {
        ctx.blackboard.drain_monitor_lines().collect()
    } else {
        Vec::new()
    };
    // The per-child UtilitySelector scores recorded this tick (BT decision
    // rationale). Drain alongside the monitor lines, before the borrows release.
    #[cfg(feature = "bot-debug")]
    let traced_utility: Vec<crate::engine::blackboard::UtilityScore> = if trace_enabled {
        ctx.blackboard.drain_utility_scores().collect()
    } else {
        Vec::new()
    };
    // The decision trace (design D32): close it (mark the winning path) for the next snapshot.
    #[cfg(feature = "bot-debug")]
    let traced_decisions = ctx.decisions.take().map(|mut trace| {
        trace.finish();
        trace
    });
    // The trace buffers give `ctx` drop glue in a `bot-debug` build, so it must be dropped before
    // the group guard it borrows; without them its borrow simply ends at its last use.
    #[cfg(feature = "bot-debug")]
    drop(ctx);
    drop(ctx_group);

    // 6b. Publish heal target for soft coordination (HealAssignment tracking).
    // Healers publish their current target so other healers can deprioritize
    // already-covered allies and spread heals across the group.
    if bot.role.is_heal() {
        let target = bot.self_current_target();
        if target != 0
            && let Some(ref gh) = bot.group_state
            && let Some(mut gs) = gh.state().try_write()
        {
            gs.publish_heal_target(bot.handle, target, now_ms);
        }
    }

    #[cfg(feature = "bot-debug")]
    store_trace(
        bot,
        now_ms,
        trace_enabled,
        traced_path,
        traced_lines,
        traced_utility,
        traced_decisions,
    );
}

/// Store a traced tick's capture onto the bot for the next inspection snapshot (`bot-debug` builds
/// only): the active path (on change, feeding both the addon BT-path push and the inspection
/// `BtTraceView`), the diagnostic lines, the utility scores and the decision trace.
#[cfg(feature = "bot-debug")]
fn store_trace<W: World + 'static>(
    bot: &mut BotState<W>,
    now_ms: u64,
    trace_enabled: bool,
    traced_path: Option<String>,
    traced_lines: Vec<String>,
    traced_utility: Vec<crate::engine::blackboard::UtilityScore>,
    traced_decisions: Option<crate::engine::decision::DecisionTrace>,
) {
    if trace_enabled {
        if let Some(path) = traced_path
            && !path.is_empty()
            && path != bot.last_bt_path
        {
            bot.last_bt_path = path;
        }
        bot.inspect.trace_lines = traced_lines;
        bot.inspect.utility_scores = traced_utility;
    }
    if let Some(trace) = traced_decisions {
        bot.why.note_decisions(&trace, now_ms);
        bot.inspect.decisions = Some((now_ms, trace));
    }
}

/// A fresh decision trace opened with the engagement policy's decision of this tick as its first
/// root (the policy runs before the trees, outside them — design D32).
#[cfg(feature = "bot-debug")]
fn policy_root(
    engage: Option<crate::bot::policy::EngageWhy>,
    focus: Option<u64>,
) -> crate::engine::decision::DecisionTrace {
    use crate::engine::bt_nodes::BtResult;
    let mut trace = crate::engine::decision::DecisionTrace::new();
    let root = trace.enter(|| "Engagement policy".to_string());
    let reason = match (engage, focus) {
        (Some(why), Some(target)) => format!("focus 0x{target:X}: {}", why.phrase()),
        (Some(why), None) => format!("no focus: {}", why.phrase()),
        (None, Some(target)) => format!("focus 0x{target:X}"),
        (None, None) => "no focus".to_string(),
    };
    trace.note(reason);
    let result = if focus.is_some() {
        BtResult::Success
    } else {
        BtResult::Failure
    };
    trace.exit(root, result);
    trace
}

/// Tick one of the bot's trees under a synthetic root node of the decision trace named `root` (the
/// trace is a forest: primary tree, encounter overlay, maintenance). Untraced — and always without
/// `bot-debug` — it is just `tree.tick(ctx)`.
#[cfg(not(feature = "bot-debug"))]
#[inline]
fn tick_tree_root<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    _root: &'static str,
    tree: &crate::engine::bt::Bt<W>,
) -> crate::engine::bt_nodes::BtResult {
    tree.tick(ctx)
}

/// Tick one of the bot's trees under a synthetic root node of the decision trace named `root` (the
/// trace is a forest: primary tree, encounter overlay, maintenance). Untraced it is just
/// `tree.tick(ctx)`.
#[cfg(feature = "bot-debug")]
fn tick_tree_root<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    root: &'static str,
    tree: &crate::engine::bt::Bt<W>,
) -> crate::engine::bt_nodes::BtResult {
    let Some(trace) = ctx.decisions.as_mut() else {
        return tree.tick(ctx);
    };
    let entered = trace.enter(|| root.to_string());
    let prev = ctx
        .interface
        .movement_arbiter()
        .map(|arbiter| arbiter.set_source(root));
    let result = tree.tick(ctx);
    if let Some(prev) = prev
        && let Some(arbiter) = ctx.interface.movement_arbiter()
    {
        arbiter.set_source(prev);
    }
    if let Some(trace) = ctx.decisions.as_mut() {
        trace.exit(entered, result);
    }
    result
}

// Top-level per-bot tick: a sequence of named phases (perception refresh,
// zone/encounter sync, command apply, travel-target FSM, perception beliefs,
// direct engagement policy, FSM determination, behavior-tree run, addon/threat pushes).
// Its length is the breadth of one game tick; the phases are extracted into
// helpers and called in order here.
/// Whether the bot has something to fight *right now* — the `engaged` input to
/// [`ActiveFsm::determine`].
///
/// The server's in-combat flag is deliberately **not** a fourth term here. That deadline lingers up
/// to 15 s after the last blow and is re-armed by every hit in either direction, so a bot whose
/// target died, evaded, or was left behind by a relocation still read as in combat with nothing to
/// acquire — and, because it was an OR term, that alone forced the Combat FSM. The combat tree then
/// had no work (`ENGAGE: no target — pass-through`, `MOVE: StickToTarget(5) FAIL (no target)`) while
/// the World tree, which is the one that moves, never ran: the bot stood frozen for the rest of the
/// window. It also defeated the engagement policy's own documented guarantee — *"with nothing to
/// fight it clears the focus and the bot drops to the World FSM, which always moves"*
/// ([`crate::bot::policy`]) — because the focus it cleared was not what held the FSM.
const fn combat_engagement(has_attackers: bool, has_focus: bool, has_target: bool) -> bool {
    has_attackers || has_focus || has_target
}

/// Keep the behavior mode in sync with battleground membership.
///
/// Entering a BG is server-driven (the bot accepted a queue pop), but the
/// behavior mode is command-driven, so nothing would otherwise route a bot
/// into its BG objective AI. While the bot is inside a battleground its mode is
/// forced to [`BehaviorMode::Bg`] (which drives `bg_subtree` / `WorldSub::Bg`);
/// the commanded mode is saved and restored when the bot leaves.
///
/// A mode set explicitly via `Bg` command before entry isn't saved, so it
/// simply persists on exit.
///
/// upstream: `PlayerBots` activates the `BGTactics` strategy on BG entry and
/// deactivates it on leave.
fn sync_battleground_mode<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::bot::settings::BehaviorMode;
    if bot.interface.is_in_battleground() {
        if bot.settings.mode != BehaviorMode::Bg {
            bot.mode_before_bg = Some(bot.settings.mode);
            bot.settings.mode = BehaviorMode::Bg;
        }
    } else if let Some(prev) = bot.mode_before_bg.take() {
        // Only un-force the mode we forced; a command may have already changed it.
        if bot.settings.mode == BehaviorMode::Bg {
            bot.settings.mode = prev;
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "flat, numbered sequence of per-tick orchestration steps; splitting scatters the order"
)]
pub fn tick<W: World + 'static>(bot: &mut BotState<W>, elapsed_ms: u32, minimal: bool) {
    use crate::engine::blackboard::{Key, Value};
    let cfg = crate::config::get();

    // 1. Capture this tick's server clock; bot/unit state is read live.
    bot.server_time_ms = bot.interface.bot_server_time_ms();
    let now_ms = bot.server_time_ms;

    // 1a. Reconcile the shared GroupState handle with the snapshot. The
    // RAII `GroupHandle` returned by the registry automatically deregisters
    // itself when dropped, so reassignment here is also how we leave the
    // previous group.
    bot.refresh_group_membership();

    // 1b. Determine AI LOD tier — scales processing depth (the nearby scan, reactive subtrees)
    // with human proximity. It does NOT skip the tick: HOW OFTEN a bot ticks is decided once, by the
    // host's Live / Coarse scheduler (`playerbot-host` `MapBotHost::tick_bots`). A second skip here
    // multiplied the two throttles, so a far bot the host picked on its slow rotation was usually
    // thrown away again — the double throttle the population model retires (bots far from every
    // human are logged out rather than throttled twice).
    bot.lod = crate::bot::lod::determine_lod(bot);

    // 1d. Open the movement window: from here to the flush after the behaviour trees, every
    // movement op any phase issues is buffered, and only the strongest request is applied (see
    // `playerbot_world::movement`). The class each phase stamps on its requests is set below.
    bot.interface.movement_begin(now_ms);
    // The arbiter's decision log (design D32) is recorded only for a traced bot (`bot-debug`).
    #[cfg(feature = "bot-debug")]
    if let Some(arbiter) = bot.interface.movement_arbiter()
        && arbiter.is_logging() != bot.trace_enabled
    {
        arbiter.set_logging(bot.trace_enabled);
    }

    // 2. Throttled attacker/nearby refresh
    if !minimal && now_ms.saturating_sub(bot.last_attackers_refresh_ms) >= cfg.attacker_refresh_ms {
        bot.attackers = bot.interface.get_attackers().to_vec();
        bot.last_attackers_refresh_ms = now_ms;
    }
    // Between refreshes an attacker the bot just killed is still in the cached list. A corpse
    // attacks nobody: drop it every tick, so no reader (the flee trigger's head count, the
    // "jumped" check, target selection) counts a dead mob as a foe — the live capture: a priest at
    // 90% health fled "outnumbered" by a live Kobold Miner and the one it had just killed.
    // upstream: `OutNumberedTrigger` / `AttackersValue` read only creatures that can still attack
    // (`CanAttackOnSight`, `IsAlive`).
    bot.attackers
        .retain(|&unit| bot.interface.unit_is_alive(unit));
    // Skip nearby scan for Background/Dormant — biggest CPU savings.
    if !minimal
        && bot.lod.should_scan_nearby()
        && now_ms.saturating_sub(bot.last_nearby_refresh_ms) >= cfg.nearby_refresh_ms
    {
        // Everything round the bot, as `TickContext::nearby` promises: the friendly units AND the
        // ones it could fight. Only the friendly scan was read, so no reader of `nearby` — a
        // questing bot's pull pick, the camp test, the pack-mate test, the aggro rings it waits
        // out of — ever saw a hostile or neutral mob; a wild bot fought only what jumped it.
        // upstream: the bot's possible targets (`PossibleTargetsValue`) and its nearest friendly
        // units are two separate scans.
        let mut units = bot
            .interface
            .get_nearby_units(cfg.nearby_scan_range, false)
            .to_vec();
        units.extend(
            bot.interface
                .get_nearby_units(cfg.nearby_scan_range, true)
                .iter()
                .copied(),
        );
        units.sort_unstable();
        units.dedup();
        bot.nearby_units = units;
        bot.last_nearby_refresh_ms = now_ms;
    }

    // 3. Zone-change detection — create or destroy encounter FSM.
    let zone_id = bot.zone_id();
    let need_new_encounter = match &bot.encounter {
        None => coordinator::encounter_for_zone::<W>(zone_id).is_some(),
        Some(enc) => enc.is_done(),
    };
    if need_new_encounter {
        bot.encounter = coordinator::encounter_for_zone(zone_id);
    }
    // If we left a known zone, clear the FSM.
    if bot.encounter.is_some() && coordinator::encounter_for_zone::<W>(zone_id).is_none() {
        bot.encounter = None;
    }

    // 4. Process push events
    process_events(bot, now_ms);

    // One-shot startup equip sweep so any upgrades already sitting in the character's bags (e.g.
    // completed quest rewards from before a restart) are equipped on the first out-of-combat tick.
    if !bot.startup_equip_checked && !bot.self_in_combat() && bot.self_is_alive() {
        bot.startup_equip_checked = true;
        bot.interface.auto_equip_upgrades();
    }

    // Keep Hunter/Warlock pet spell ranks in sync on login, pet level-up, or pet swap
    // (e.g. Warlock summoning a different demon or a Hunter pet dinging independently).
    if matches!(
        bot.class,
        crate::bot::state::PlayerClass::Hunter | crate::bot::state::PlayerClass::Warlock
    ) && bot.interface.factory_bot_has_pet()
    {
        let sig = (
            bot.interface.factory_pet_entry(),
            bot.interface.factory_pet_level(),
        );
        if sig.1 > 0 && bot.last_pet_spell_sync != Some(sig) {
            bot.last_pet_spell_sync = Some(sig);
            crate::factory::pet::init_pet_spells_in(&mut bot.interface);
        }
    }

    // 4.1 Sync local encounter FSM → shared GroupState.
    // Every bot writes its local view; since all bots in the same zone see
    // the same events, they converge on the same state. The write is cheap
    // (try_write fails silently if another bot holds the lock).
    sync_encounter_to_group(bot, now_ms);

    // 4.2 Auto-respond to pending group invites (PlayerBots parity).
    // (Ready checks are answered by the `answer_ready_check` behaviour, on the
    // `ReadyCheckRequested` event the host delivers — never polled.)
    bot.interface.accept_group_invite();

    // 4.5 Process pending chat commands → mutate settings. A command's own movement (come, stay,
    // move-to) is the strongest request of the tick.
    let prev_class = bot
        .interface
        .movement_set_class(playerbot_world::MoveClass::Commanded);
    #[cfg(feature = "bot-debug")]
    set_move_source(bot, "chat command");
    crate::commands::process_commands(bot);
    #[cfg(feature = "bot-debug")]
    set_move_source(bot, "");
    bot.interface.movement_set_class(prev_class);

    // 4.55 Force BG mode inside a battleground / restore it on leave (see helper).
    sync_battleground_mode(bot);

    // 4.6 Update travel target FSM — check status, sync to blackboard.
    update_travel_target(bot, now_ms);

    // ── Perception refresh ───────────────────────────────────────────
    //
    // The BDI desire-scoring and GOAP planning that once consumed these beliefs are GONE — the bot's
    // behaviour is decided directly by `bot::policy` (engagement, phase 5) and the World-tree mode
    // fall-through, not by scored desires and plans. We still refresh the cheap perception beliefs
    // (group vitals, self state, encounter-active) that encounter and inspection code reads, and
    // publish the LOD tier for the trees.
    populate_group_beliefs(bot);
    crate::bdi::beliefs::update(
        &mut bot.bdi.beliefs,
        &bot.interface,
        bot.handle,
        &bot.attackers,
    );
    bot.bdi.beliefs.encounter_active = bot.encounter.as_ref().is_some_and(|enc| enc.is_active());
    {
        use crate::engine::blackboard::{Key, Value};
        bot.blackboard
            .set(Key::AiLodTier, Value::U32(bot.lod as u32));
    }

    // Out-of-combat PURPOSE (autonomous bots, design D23): what to pursue between fights — quest
    // hub / gather / travel / town. First the bookkeeping: count a kill when the mob the bot fought
    // has died, and refresh the idle clock on ANY meaningful activity (a fight, looting, gathering,
    // eating, an errand, walking to a destination — not only combat, which drifted every busy bot
    // to town after 180 s). A grouped bot serves its master and has no self-directed purpose, so it
    // keeps its default. Read by the World tree (which behaviour and travel destination to pursue).
    if crate::bot::policy::is_autonomous(bot) {
        crate::bot::purpose::observe(bot, now_ms);
        crate::bot::purpose::update(bot, now_ms);
    } else if bot.last_action_ms == 0 {
        bot.last_action_ms = now_ms;
    }
    bot.blackboard
        .set(Key::BotPurpose, Value::U32(bot.purpose.as_u32()));

    // ── End perception refresh ───────────────────────────────────────

    // 4.95 RTSC forced-intention consumer.
    //
    // RTSC moves bypass GOAP — they are positional, not goal-shaped.
    // Drive `move_to` (and the two-stage jump rotation) every tick
    // until arrival, then clear the intention. This is what makes the
    // RTSC waypoint persist across ticks instead of getting clobbered
    // by follow / combat movement. See `playerbot-rs/GAPS.md` Gaps
    // #10-#13.
    let prev_class = bot
        .interface
        .movement_set_class(playerbot_world::MoveClass::Commanded);
    #[cfg(feature = "bot-debug")]
    set_move_source(bot, "RTSC waypoint");
    tick_rtsc_forced_intention(bot);
    #[cfg(feature = "bot-debug")]
    set_move_source(bot, "");
    bot.interface.movement_set_class(prev_class);

    // 5. Determine ActiveFsm (Dead > Combat > World)
    //
    // The bot's engagement is decided directly by the policy (`bot::policy`): what should this bot
    // be fighting THIS tick? It seeds `settings.focus_target`, which trips the combat FSM below so
    // the class rotation / reactive / targeting leaves engage it — the same path a `.attack` command
    // uses. This ONE stateless decision replaces the old BDI desire-scoring → GOAP planning → mode-
    // gated fall-through and the anti-wedge watchdogs (`promote_engage_target`,
    // `abandon_unreachable_focus`, `anti_deadlock_watchdog`) that existed only to rescue the stale
    // state that pipeline left behind. Being stateless, it cannot wedge: with nothing to fight it
    // clears the focus and the bot drops to the World FSM (follow / grind / travel), which always
    // moves. Player commands / RTSC (a live `forced_intention`) stay authoritative — the policy does
    // not override them.
    retire_ended_pull_order(bot);
    retire_ended_fetch(bot);
    // When the bot dies, drop any stale commanded focus, forced intention (`attack` / `pull` /
    // RTSC), and stall blacklist from the fight that killed it. Otherwise a prior `attack` order on
    // a mob that evaded back to spawn (so `can_attack` stays true!) survives death and keeps
    // `command_owns_focus` returning `true` after resurrection, short-circuiting the engagement
    // policy (`DefendSelf` / `DefendGroup` / `AssistMaster`) so the bot never auto-assists again
    // until manually ordered `attack`.
    if !bot.self_is_alive() {
        bot.settings.focus_target = None;
        bot.settings.focus_commanded = false;
        if bot.bdi.forced_intention.is_some() {
            bot.bdi.forced_intention = None;
            bot.bdi.intention_changed = true;
        }
        bot.blackboard.clear(Key::BadTargetHandle);
        bot.blackboard.clear(Key::BadTargetUntilMs);
    }
    crate::bot::policy::apply(bot);

    // Drop a focus whose target is no longer attackable (dead / evading / crowd-controlled).
    if let Some(focus) = bot.settings.focus_target
        && !bot.interface.can_attack(focus)
    {
        bot.settings.focus_target = None;
    }
    // A finished command must not pin the bot: when the commanded target is gone (dead / evading),
    // or a targetless KillTarget order has no focus left, retire the forced intention so
    // `command_owns_focus` stops short-circuiting the policy — otherwise it stays true forever and
    // the bot never runs its assist / re-acquire path, sitting inert through the WHOLE next fight.
    if let Some(fi) = bot.bdi.forced_intention {
        let stale = match fi.target() {
            Some(target) => !bot.interface.can_attack(target),
            None => {
                matches!(
                    fi,
                    crate::bdi::intentions::ForcedIntention::Desire {
                        desire: crate::bdi::desires::DesireKind::KillTarget,
                        ..
                    }
                ) && bot.settings.focus_target.is_none()
            }
        };
        if stale {
            bot.settings.focus_target = None;
            bot.bdi.forced_intention = None;
            bot.bdi.intention_changed = true;
        }
    }
    // A pull that ended before its pull action landed (timed out, its mob gone, an add on the bot)
    // leaves no order behind: drop the focus and the order on that mob, or the combat pipeline would
    // walk on and body-pull it.
    if let Some(abandoned) = bot.blackboard.get_handle(Key::PullAbandoned) {
        bot.blackboard.clear(Key::PullAbandoned);
        if bot.settings.focus_target == Some(abandoned) {
            bot.settings.focus_target = None;
        }
        if bot.bdi.forced_intention.and_then(|fi| fi.target()) == Some(abandoned) {
            bot.bdi.forced_intention = None;
            bot.bdi.intention_changed = true;
        }
    }
    // A target only counts while it is still attackable: a ranged bot engages by SELECTION
    // (`TickContext::engage`), and a selection — unlike a melee victim — outlives its target's
    // death, so a dead/evaded selected mob would otherwise hold the Combat FSM with nothing to do.
    //
    // And a selection only counts while its unit is fighting the bot (or the bot's pet): a mob the
    // bot fled from, that evaded home or that it merely looked at stays selected, and once it was
    // attackable again it held the Combat FSM with a combat tree that had nothing to open on — no
    // attacker, no focus — while the World tree, the one that moves, never ran (the live wedge:
    // `Fighting Mangy Wolf (100%)` for three minutes, the wolf 155 yards off at its spawn). The
    // bot's own pull is a focus ([`crate::bot::policy`]), not a selection. A mob running away at
    // low health has no victim but still holds the bot on its threat list, so it is still this
    // fight: dropping it let the runner fetch its camp while the bot sat down to eat (live: a
    // Defias Bandit fled at 23%, the mage rested, walked on and died to three Bandits). An evaded
    // mob's threat is wiped, so the wedge above stays released. upstream:
    // `AttackersValue::InCombat` (the target's threat on / victim is the bot or its pet).
    let current_target = bot.self_current_target();
    let pet = bot.interface.pet_handle();
    let fights_me = |unit: playerbot_world::UnitHandle| {
        let victim = bot.interface.unit_current_target(unit);
        let on_threat = |member: playerbot_world::UnitHandle| {
            member != 0 && bot.interface.get_unit_threat(unit, member) > 0.0
        };
        (victim != 0 && (victim == bot.handle || victim == pet))
            || on_threat(bot.handle)
            || on_threat(pet)
    };
    let engaged = combat_engagement(
        !bot.attackers.is_empty(),
        bot.settings.focus_target.is_some(),
        current_target != 0
            && bot.interface.can_attack(current_target)
            && fights_me(current_target),
    );
    let active_fsm = ActiveFsm::determine(bot.self_is_alive(), engaged);
    bot.active_fsm = active_fsm;

    // 5.1 FSM transition detection — fire entry/exit actions on state change.
    let prev_fsm = bot.prev_active_fsm;
    if active_fsm != prev_fsm {
        on_fsm_exit(bot, prev_fsm);
        on_fsm_enter(bot, active_fsm);
        bot.prev_active_fsm = active_fsm;
    }
    // A pull is a combat-tree affair: a bot out of the Combat FSM (its pull order dropped, dead) has
    // no pull left to make — end it, so the pet does not stay passive.
    if active_fsm != ActiveFsm::Combat && bot.blackboard.pull.is_some() {
        crate::combat::pull::end_pull(&mut bot.interface, &mut bot.blackboard);
    }

    // Write FSM state to blackboard so BT nodes can read it.
    bot.blackboard
        .set(Key::ActiveFsmState, Value::U32(active_fsm as u32));

    // Track the death-count progress signals (XP gain / honorable kills) every tick; the death edge
    // itself is counted in `on_fsm_enter(Dead)`.
    track_death_count(bot);
    recovery_tick(bot);

    // 5a. Derive World sub-state when in World FSM.
    if active_fsm == ActiveFsm::World {
        let is_traveling = bot.travel_target.is_active();
        // Purposeful recovery (eat/drink) refreshes `RecoverActiveMs` each tick; a fresh stamp
        // means the bot is resting, not following, so the sub-state must read `Rest`. Passive idle
        // regen never sets this key (mirrors the no-progress watchdog's `recovering` test).
        let is_resting = bot
            .blackboard
            .get_u64(Key::RecoverActiveMs)
            .is_some_and(|stamp| now_ms.saturating_sub(stamp) < 8_000);
        let world_sub = if is_traveling {
            WorldSub::Travel
        } else {
            WorldSub::derive(bot.settings.mode, is_resting)
        };
        bot.blackboard
            .set(Key::WorldSubState, Value::U32(world_sub as u32));

        // 5b. WorldSub transition detection — record the new sub-state for change detection and the
        // inspection `world_sub` label.
        if world_sub != bot.prev_world_sub {
            bot.prev_world_sub = world_sub;
        }
    }

    run_behavior_trees(bot, now_ms, elapsed_ms, minimal);

    // 6b'. A fight ends any errand walk: a bot attacked on a travel leg must not keep walking it.
    if active_fsm == ActiveFsm::Combat {
        halt_errand_walk_in_combat(bot);
    }

    // 6c. Close the movement window: apply the one request that won this tick.
    let _ = bot.interface.movement_flush();
    // Keep the arbiter's commitment for the "why" line, and its decision log for a traced bot
    // (`bot-debug` builds only).
    #[cfg(feature = "bot-debug")]
    if let Some(arbiter) = bot.interface.movement_arbiter() {
        let committed = arbiter.committed();
        let log = arbiter.is_logging().then(|| arbiter.log().to_vec());
        bot.why.committed_move = committed;
        bot.inspect.arbiter_log = log.unwrap_or_default();
    }

    // 7. Addon state pushes — send structured updates to subscribed addons.
    if !bot.addon_subs.is_empty() && now_ms.saturating_sub(bot.last_addon_push_ms) >= 2000 {
        push_addon_state(bot, now_ms);
        bot.last_addon_push_ms = now_ms;
    }

    // 8. KLHThreatMeter broadcast — send threat to group so human players
    //    with KTM installed can see bot threat values.
    broadcast_ktm_threat(bot, now_ms);

    // 8a. Refresh the inspection cache (name/vitals/target) while the map is still bound, so a
    // between-ticks snapshot can read the cheap core fields without a live map.
    #[cfg(feature = "bot-debug")]
    crate::bot::inspect::refresh_cache(bot);

    // 9. Advance timers
    bot.timers.advance(now_ms);
}

/// Name the requester of the movement ops issued from now on, for a traced bot's arbiter decision
/// log (a no-op unless the log is being recorded).
#[cfg(feature = "bot-debug")]
fn set_move_source<W: World + 'static>(bot: &mut BotState<W>, source: &'static str) {
    if let Some(arbiter) = bot.interface.movement_arbiter()
        && arbiter.is_logging()
    {
        arbiter.set_source(source);
    }
}

/// Broadcast this bot's threat to the group via the `KLHThreatMeter` addon
/// protocol. Mirrors the update cadence from `KTM_Net.lua:updatethreattoraid`:
///   - 500ms when threat is changing
///   - 5000ms when stable
///   - skip entirely when threat is 0 and was already 0
fn broadcast_ktm_threat<W: World + 'static>(bot: &mut BotState<W>, now_ms: u64) {
    // Only broadcast when grouped with a human player.
    if bot.master_guid.is_none() || bot.group_size() == 0 {
        return;
    }

    // Determine current threat on our target.
    let target = bot.self_current_target();
    let threat_int = if target != 0 && bot.self_in_combat() {
        crate::num::trunc_f32_i64(bot.interface.get_unit_threat(target, bot.handle))
    } else {
        0
    };

    // Don't send when threat is 0 and was already 0.
    if threat_int == 0 && bot.last_ktm_threat_sent == 0 {
        return;
    }

    // Throttle: 500ms if value changed, 5000ms if stable.
    let interval = if threat_int == bot.last_ktm_threat_sent {
        5000
    } else {
        500
    };
    if now_ms.saturating_sub(bot.last_ktm_threat_time_ms) < interval {
        return;
    }

    // Send the update.
    let msg = format!("t {threat_int}");
    bot.interface.send_group_addon("KLHTM", &msg);
    bot.last_ktm_threat_sent = threat_int;
    bot.last_ktm_threat_time_ms = now_ms;
}

/// Resolve the active boss unit handle by `npc_entry` from the encounter FSM.
///
/// Scans, in priority order: current target, attackers, nearby units. Returns
/// `0` when there is no encounter active, no known boss entry, or no match.
/// This is used by HP polling and belief population so HP-gated phase
/// transitions fire correctly for bots that aren't directly targeting the boss.
fn resolve_boss_handle<W: World + 'static>(bot: &BotState<W>) -> playerbot_world::UnitHandle {
    let Some(enc) = bot.encounter.as_ref() else {
        return 0;
    };
    let boss_entry = enc.boss_entry();
    if boss_entry == 0 {
        return 0;
    }
    // 1. Current target
    let target = bot.self_current_target();
    if target != 0 && bot.interface.unit_npc_entry(target) == boss_entry {
        return target;
    }
    // 2. Attackers
    for &h in &bot.attackers {
        if h == 0 {
            continue;
        }
        if bot.interface.unit_npc_entry(h) == boss_entry {
            return h;
        }
    }
    // 3. Nearby units (most expensive — bounded by LOD scan range)
    for &h in &bot.nearby_units {
        if h == 0 {
            continue;
        }
        if bot.interface.unit_npc_entry(h) == boss_entry {
            return h;
        }
    }
    0
}

/// Read boss HP as a fraction (0.0..=1.0) from the resolved boss handle.
/// Returns 1.0 when no boss is resolvable so HP-gated transitions don't fire
/// spuriously on the idle value.
fn resolve_boss_hp_pct<W: World + 'static>(bot: &BotState<W>) -> f32 {
    let handle = resolve_boss_handle(bot);
    if handle == 0 {
        return 1.0;
    }
    if bot.interface.unit_max_health(handle) == 0 {
        return 1.0;
    }
    (crate::num::f32_from_u32(bot.interface.unit_health(handle))
        / crate::num::f32_from_u32(bot.interface.unit_max_health(handle)))
    .clamp(0.0, 1.0)
}

/// Squared 3D distance considered "arrived" at an RTSC waypoint.
/// Slightly larger than the regular pathing tolerance because RTSC
/// targets are master-clicked terrain points where the master rarely
/// cares about sub-yard precision.
const RTSC_ARRIVAL_DIST_SQ: f32 = 4.0; // 2 yards

/// Drive an active [`ForcedIntention::MoveToRtsc`] /
/// [`ForcedIntention::JumpRtsc`] each tick. Issues `move_to` until the
/// bot is within [`RTSC_ARRIVAL_DIST_SQ`] of the target, then clears
/// the intention. The two-stage jump flips `at_stage_two` once stage
/// one is reached and fires `bot_jump()` on the second arrival.
///
/// This is the consumer that makes RTSC moves survive across BT ticks
/// (Gap #10) and replaces the never-wired `RtscConsumeMoveQueue` BT
/// leaf (Gap #11). The jump executor (Gap #12) is the same function
/// because both kinds share the same forced-intention slot.
fn tick_rtsc_forced_intention<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::bdi::intentions::ForcedIntention;

    let Some(forced) = bot.bdi.forced_intention else {
        return;
    };
    let pos = bot.self_pos();
    match forced {
        ForcedIntention::MoveToRtsc { x, y, z, exact: _ } => {
            let dx = pos.x - x;
            let dy = pos.y - y;
            let dz = pos.z - z;
            if dx * dx + dy * dy + dz * dz <= RTSC_ARRIVAL_DIST_SQ {
                // Arrived — drop the intention so autonomous behaviour
                // resumes next tick.
                bot.bdi.forced_intention = None;
                bot.bdi.intention_changed = true;
            } else {
                bot.interface.move_to(x, y, z);
            }
        }
        ForcedIntention::JumpRtsc {
            stage1,
            stage2,
            at_stage_two,
        } => {
            let target = if at_stage_two { stage2 } else { stage1 };
            let dx = pos.x - target.0;
            let dy = pos.y - target.1;
            let dz = pos.z - target.2;
            if dx * dx + dy * dy + dz * dz <= RTSC_ARRIVAL_DIST_SQ {
                if at_stage_two {
                    use crate::bot::settings::{BotStateKind, StrategyFlags};
                    // Stage two reached — fire the actual jump and clear
                    // both the intention and the strategy bit.
                    bot.interface.bot_jump();
                    bot.bdi.forced_intention = None;
                    bot.bdi.intention_changed = true;
                    bot.settings.rtsc_waypoints.remove(crate::rtsc::JUMP_SLOT);
                    bot.settings
                        .rtsc_waypoints
                        .remove(crate::rtsc::JUMP_POINT_SLOT);
                    bot.settings
                        .strategies
                        .get_mut(BotStateKind::NonCombat)
                        .remove(StrategyFlags::RTSC_JUMP);
                } else {
                    // Stage one reached — flip to stage two and start
                    // moving toward the jump point on the next tick.
                    bot.bdi.forced_intention = Some(ForcedIntention::JumpRtsc {
                        stage1,
                        stage2,
                        at_stage_two: true,
                    });
                }
            } else {
                bot.interface.move_to(target.0, target.1, target.2);
            }
        }
        ForcedIntention::Desire { .. } => {
            // Non-RTSC forced intention — the target is engaged by the combat
            // policy / BT path, not the positional RTSC consumer.
        }
    }
}

/// The active-duty gear set a bot should wear after a combat-state edge, or `None` when it should
/// not swap. Only a coordinator-assigned **tank** swaps (a dual-role bot built with a defensive set):
/// it wears its [`Tank`](crate::bot::events::GearSet::Tank) set while fighting and its
/// [`Dps`](crate::bot::events::GearSet::Dps) set otherwise (§9 / D9). A pure DPS/healer — or an
/// unassigned solo bot — carries no second set and never swaps. Pure so it is unit-testable in
/// isolation from the tick's world plumbing. `now_in_combat` is the freshly-read combat flag.
fn gear_swap_for_combat_edge(
    assigned_role: Option<playerbot_world::BotRole>,
    now_in_combat: bool,
) -> Option<crate::bot::events::GearSet> {
    use crate::bot::events::GearSet;
    assigned_role
        .is_some_and(playerbot_world::BotRole::is_tank)
        .then_some(if now_in_combat {
            GearSet::Tank
        } else {
            GearSet::Dps
        })
}

/// Push the host-side **self-state** events onto the bot's event queue, synthesised from
/// change-detected per-tick state (the counterpart of the FFI push producers). Two bridges:
///
/// - **Inventory version → [`ItemReceived`](crate::bot::events::BotEvent::ItemReceived).** The map
///   bumps a per-bot inventory counter whenever the bot *receives* an item (loot / quest / vendor /
///   roll / trade / mail — see world-core `note_bot_item_received`); a change since last tick becomes
///   one event, whose handler runs a single strict-upgrade equip pass. The event-driven replacement
///   for the deleted 5 s `AutoEquipUpgrades` poll — it reacts to a receipt instead of re-scanning
///   bags forever (no weapon ping-pong). See `docs/design/bot-event-driven-brain.md` §8 Round 1.
/// - **Combat-state edge → [`GearSetSwap`](crate::bot::events::BotEvent::GearSetSwap).** A bot the
///   coordinator assigned the TANK slot wears its defensive set only while actually fighting: it
///   swaps to its `tank` set as it engages and back to its `dps` set as it disengages (§9 / D9). The
///   second equip trigger beside `ItemReceived`; only an assigned tank carries a second set, so
///   nothing else swaps.
///
/// - **Core notice poll → [`CoreNotice`](crate::bot::events::BotEvent::CoreNotice).** The notices
///   the core holds past the last sequence number seen (a door that refused the bot, a master it
///   saw step through a portal), one event each.
///
/// All are read-only change-detects (a monotonic counter, the combat flag, a sequence number), so
/// this is safe in the off-thread decide phase.
/// The `/say` line a bot speaks when the raid coordinator binds it to `slot` — one *distinct* call per
/// slot (MT ≠ OT1 ≠ OT2 ≠ …), so the master hears a real raid's assignments rather than a chorus of
/// "tank". Pure so the wording (the live observable) is unit-testable. See
/// `docs/design/bot-role-and-raid-coordination.md` §8.
fn slot_narration(slot: playerbot_world::RaidSlot) -> String {
    use playerbot_world::RaidSlot;
    match slot {
        RaidSlot::MainTank => "Main tank — I've got the boss.".to_owned(),
        RaidSlot::OffTank(n) => format!("Off-tank {n} — I'll hold the adds."),
        RaidSlot::Healer(n) => format!("On heals — healer {n}."),
        RaidSlot::Dps(n) => format!("On DPS — slot {n}."),
    }
}

fn synthesize_self_state_events<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::bot::events::BotEvent;
    // Last tick's upgrade pass has applied: a stored tank set follows it (design D9).
    if std::mem::take(&mut bot.tank_set_refresh_due) {
        let tank = crate::bot::events::GearSet::Tank.outfit_name();
        if crate::commands::outfit::has_named(bot, tank) {
            crate::commands::outfit::store_worn_as(&bot.interface, tank);
        }
    }
    let (inv_version, last_item) = bot.interface.bot_inventory_version();
    if inv_version != bot.last_inventory_version {
        bot.last_inventory_version = inv_version;
        bot.events.lock().push_back(BotEvent::ItemReceived {
            item: last_item.into(),
        });
    }

    for notice in bot.interface.bot_notices(bot.last_notice_seq) {
        bot.last_notice_seq = bot.last_notice_seq.max(notice.seq);
        bot.events.lock().push_back(BotEvent::CoreNotice {
            kind: notice.kind,
            to: notice.to,
            text: notice.text,
        });
    }

    let in_combat = bot.self_in_combat();
    if in_combat != bot.was_in_combat {
        bot.was_in_combat = in_combat;
        if let Some(set) = gear_swap_for_combat_edge(bot.assigned_role, in_combat) {
            bot.events.lock().push_back(BotEvent::GearSetSwap { set });
        }
        // Combat-exit edge: a bot that just spent its quiver restocks before the next pull. Only
        // checked on this edge (and only for the three ammo classes with an ammo-drawing weapon),
        // so it costs one bag count per fight rather than a per-tick poll.
        if !in_combat && let Some(plan) = ammo_restock_plan(bot) {
            bot.events.lock().push_back(BotEvent::RangedAmmoLow {
                item: plan.entry.into(),
                quantity: plan.quantity,
                load_as_ammo: plan.load_as_ammo,
            });
        }
    }
}

/// Whether the bot's ranged ammo has run low enough to restock, and for how much. Shares the
/// factory's restock policy so runtime top-ups and character generation agree on counts.
fn ammo_restock_plan<W: World + 'static>(
    bot: &BotState<W>,
) -> Option<crate::factory::ammo::RestockPlan> {
    crate::engine::bt::ammo_plan_for(&bot.interface, bot.self_class_id(), bot.self_level())
}

fn process_events<W: World + 'static>(bot: &mut BotState<W>, _now_ms: u64) {
    // Determine boss HP for FSM updates.
    //
    // The encounter FSM needs HP of the *boss* — not whatever the bot is
    // currently targeting. A DPS bot might target an add, a healer might
    // target the tank, etc. Use the encounter's boss entry to find the
    // correct unit, scanning attackers, current target, and nearby units.
    let boss_hp_pct = resolve_boss_hp_pct(bot);

    let now_ms = bot.server_time_ms;

    // Synthesise the host-side self-state events (item receipt, combat-edge gear swap) from
    // change-detected per-tick state, pushing them onto the same queue the FFI producers use.
    synthesize_self_state_events(bot);

    // Drain the mutex-protected event queue into a local vec. This is
    // critical for thread safety — push-event FFI functions can fire from
    // the session thread while we run on the map-worker thread.
    let events: Vec<_> = bot.events.lock().drain(..).collect();

    // First pass: convert bot events to encounter events and dispatch.
    for event in events {
        use crate::bot::events::BotEvent;

        let enc_event = match &event {
            BotEvent::UnitSpellCast {
                caster,
                spell_id,
                target: _,
                success,
            } => Some(EncounterEvent::SpellCast {
                caster: *caster,
                spell_id: *spell_id,
                success: *success,
            }),
            BotEvent::AuraChanged {
                unit,
                spell_id,
                applied,
                ..
            } => Some(EncounterEvent::AuraChanged {
                unit: *unit,
                spell_id: *spell_id,
                applied: *applied,
            }),
            BotEvent::UnitDied { victim, .. } => Some(EncounterEvent::UnitDied { victim: *victim }),
            BotEvent::ItemReceived { .. }
            | BotEvent::LeveledUp { .. }
            | BotEvent::MasterChanged { .. }
            | BotEvent::RoleAssigned { .. }
            | BotEvent::SlotAssigned { .. }
            | BotEvent::OrdersAssigned { .. }
            | BotEvent::Narrate { .. }
            | BotEvent::MarkTarget { .. }
            | BotEvent::PullOrder { .. }
            | BotEvent::UseObject { .. }
            | BotEvent::StartReadyCheck
            | BotEvent::ReadyCheckRequested { .. }
            | BotEvent::GearSetSwap { .. }
            | BotEvent::RangedAmmoLow { .. }
            | BotEvent::CoreNotice { .. }
            | BotEvent::DamageTaken { .. }
            | BotEvent::PacketIn { .. }
            | BotEvent::PacketOut { .. } => None,
        };

        // Dispatch to encounter FSM.
        if let (Some(enc_ev), Some(enc)) = (enc_event, &mut bot.encounter) {
            enc.update(&enc_ev, boss_hp_pct, now_ms);
        }

        // Non-encounter side effects: blackboard bookkeeping + the event-driven brain's one-shot
        // reactions (equip on item receipt, train on ding). Split out to keep this loop compact.
        apply_bot_event_side_effects(bot, &event);
    }

    // Regular tick: update encounter FSM with None event (HP polling).
    if let Some(enc) = &mut bot.encounter {
        use crate::engine::blackboard::{Key, Value};
        enc.update(&EncounterEvent::None, boss_hp_pct, now_ms);
        // Write encounter hints to blackboard for BT nodes.
        // Current phase — read by phase-gated BT leaves and overlay trees.
        bot.blackboard
            .set(Key::CurrentEncounterPhase, Value::U32(enc.phase_id()));
        let zone = enc.safe_zone_hint();
        if zone > 0 {
            bot.blackboard
                .set(Key::EncounterSafeZone, Value::U32(u32::from(zone)));
        } else {
            bot.blackboard.clear(Key::EncounterSafeZone);
        }
    } else {
        // No encounter — clear stale phase/zone blackboard entries so
        // gated BT leaves don't read values from a previous encounter.
        use crate::engine::blackboard::Key;
        bot.blackboard.clear(Key::CurrentEncounterPhase);
        bot.blackboard.clear(Key::EncounterSafeZone);
    }

    // Boss detection: when the encounter FSM has no active boss yet, scan
    // the bot's target and attackers for known boss NPC entries. This is
    // how instance wrappers (MC, BWL, etc.) learn which boss fight is
    // happening and switch to the correct sub-FSM.
    if bot.self_in_combat()
        && let Some(enc) = &mut bot.encounter
        && enc.boss_entry() == 0
    {
        // Check current target first. Read via the interface field so
        // the borrow is disjoint from the `&mut bot.encounter` above.
        let target = bot.interface.unit_current_target(bot.handle);
        if target != 0 && bot.interface.unit_npc_entry(target) != 0 {
            enc.set_boss_entry(bot.interface.unit_npc_entry(target));
        }
        // If still no boss, scan attackers.
        if enc.boss_entry() == 0 {
            for &attacker in &bot.attackers {
                if bot.interface.unit_npc_entry(attacker) != 0 {
                    enc.set_boss_entry(bot.interface.unit_npc_entry(attacker));
                    if enc.boss_entry() != 0 {
                        break;
                    }
                }
            }
        }
    }

    // If bot entered combat, notify encounter FSM.
    if bot.self_in_combat()
        && let Some(enc) = &mut bot.encounter
        && !enc.is_active()
    {
        enc.update(&EncounterEvent::CombatStarted, boss_hp_pct, now_ms);
    }
}

/// A received item's strict-upgrade equip pass and re-enchant (`ItemReceived`); the tick after it
/// applies, a stored tank set follows what the bot now wears (design D9).
fn upgrade_on_receipt<W: World + 'static>(bot: &mut BotState<W>) {
    if bot.self_in_combat() || !bot.self_is_alive() {
        // Armor / off-hand swaps are refused in combat (`EQUIP_ERR_NOT_IN_COMBAT`): defer the
        // equip sweep to the first out-of-combat alive tick (`startup_equip_checked`) instead of
        // dropping dungeon-looted upgrades in the bags forever.
        bot.startup_equip_checked = false;
        return;
    }
    bot.interface.auto_equip_upgrades();
    bot.interface.factory_enchant_all_equipment();
    bot.tank_set_refresh_due = true;
}

/// A route step's object (design §16 D28): the coordinator's `UseObject`, sent once the leader of
/// a bot-led run stands at it, and again only for a door that stayed shut.
fn use_route_object<W: World + 'static>(bot: &mut BotState<W>, go: playerbot_world::UnitHandle) {
    if !bot.interface.use_gameobject(go) {
        tracing::debug!(bot = bot.handle, go, "route object is gone; nothing to use");
    }
}

/// Whisper one core travel notice to the master: refusals and too-far notices always (the master
/// needs to know why the bot is not following), narration only at high verbosity (D12).
fn whisper_core_notice<W: World + 'static>(
    bot: &mut BotState<W>,
    kind: playerbot_world::BotNoticeKind,
    to: u64,
    text: &str,
) {
    if to == bot.handle {
        return;
    }
    if !kind.is_narration()
        || bot.settings.narration_verbosity == crate::bot::settings::NarrationVerbosity::High
    {
        bot.interface.whisper(to, text);
    }
}

/// Mark a ready check `requester` started as pending, for the `answer_ready_check` behaviour.
fn note_ready_check<W: World + 'static>(bot: &mut BotState<W>, requester: u64) {
    use crate::engine::blackboard::{Key, Value};
    bot.blackboard
        .set(Key::ReadyCheckRequestedBy, Value::U64(requester));
}

/// The non-encounter side effects of one drained [`BotEvent`]: blackboard bookkeeping plus the
/// event-driven brain's one-shot reactions. Split out of [`process_events`] to keep that loop
/// compact. Runs in the decide phase, so each mutating call records a `BotIntent` applied on the
/// map thread. See `docs/design/bot-event-driven-brain.md` §8.
#[expect(
    clippy::too_many_lines,
    reason = "flat match dispatching one-shot side effects per BotEvent variant"
)]
fn apply_bot_event_side_effects<W: World + 'static>(
    bot: &mut BotState<W>,
    event: &crate::bot::events::BotEvent,
) {
    use crate::bot::events::BotEvent;
    match event {
        // A kill decrements the tracked adds count that adds-phase gating reads.
        BotEvent::UnitDied { .. } => {
            use crate::engine::blackboard::{Key, Value};
            if let Some(count) = bot.blackboard.get_u32(Key::AddCount)
                && count > 0
            {
                bot.blackboard.set(Key::AddCount, Value::U32(count - 1));
            }
        }
        // Event-driven gear: a received item triggers one strict-upgrade equip pass, then a re-enchant
        // of what's now worn (records `BotAutoEquipUpgrades` then `BotEnchantAllEquipment` intents,
        // applied in that order — the equip→enchant coupling the deleted 5 s poll had). Gear only ever
        // changes on this event, so it never downgrades and never ping-pongs. (Round 1.)
        BotEvent::ItemReceived { .. } => upgrade_on_receipt(bot),
        // The core's travel notices: a refusal or a too-far is what the master needs to know (why
        // the bot is not following), so it is always said; a "Wait for me" is narration and waits
        // for high verbosity (D12).
        BotEvent::CoreNotice { kind, to, text } => whisper_core_notice(bot, *kind, *to, text),
        // Event-driven training: on a ding, learn the new level's class-quest spells (and, only with
        // `auto_learn_trainer_spells`, the trainer spells too — Silvermoon bots pay their trainers
        // instead, see the `train_class` behaviour) and spend the freed talent points along the
        // fixed spec build — once, replacing the 60 s LearnTrainerSpells/ApplyTalentBuild polls. Both
        // calls are self-gating, so a redundant event is harmless. NEVER touches gear (law §7.3).
        // upstream: greenbots `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Learn]`
        BotEvent::LeveledUp { .. } => {
            if crate::config::get().auto_learn_trainer_spells {
                bot.interface.bot_learn_class_level_spells(true);
            } else {
                bot.interface.bot_learn_class_quest_spells();
            }
            // A player's own always-online character leaves its new points for its owner.
            if !bot.interface.self_is_owned_character() {
                crate::factory::talents::init_talents_tree_in(&mut bot.interface, true);
            }
            // Refresh Hunter/Warlock pet spell ranks on level-up (and clear the cached
            // `(entry, level)` signature so a pet that dings a tick later also syncs).
            if matches!(
                bot.class,
                crate::bot::state::PlayerClass::Hunter | crate::bot::state::PlayerClass::Warlock
            ) {
                bot.last_pet_spell_sync = None;
                crate::factory::pet::init_pet_spells_in(&mut bot.interface);
            }
        }
        // Event-driven ammo: a bot that shot itself dry restocks as it leaves combat, so its next
        // ranged pull can actually fire. Grants the ammo the same way the factory's `InitAmmo` step
        // does (bots are stocked, not shopped for) and selects it as the loaded ammo — without the
        // selection, `PLAYER_AMMO_ID` stays 0 and the shot is still refused for want of ammo. A
        // *thrown* weapon is stocked but not loaded: `Player::CanUseAmmo` refuses `INVTYPE_THROWN`,
        // and a thrown weapon is spent from the ranged equipment slot anyway.
        BotEvent::RangedAmmoLow {
            item,
            quantity,
            load_as_ammo,
        } => restock_ammo(bot, *item, *quantity, *load_as_ammo),
        // One-shot re-orientation when the authoritative group leader changes. A prior leader's
        // target or travel job must never survive the hand-off: it can strand an expelled bot or pull
        // the survivors back toward a departed human. The next decision either follows the new leader
        // or, when the bot is now solo, immediately selects its autonomous purpose.
        //
        // The default strategy kit is rebuilt for the new context (`ResetStrategies`): a bot adopted
        // by a human drops the random-bot autonomy kit, one that went solo gets it back.
        BotEvent::MasterChanged { .. } => {
            bot.assigned_role = None;
            bot.assigned_slot = None;
            bot.settings.focus_target = None;
            crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
            bot.interface.clear_travel_target();
            crate::bot::init::rebuild_strategies(bot);
        }
        // The per-map coordinator assigned this bot a role/slot. Apply it (brain state the reactive BT
        // reads). The cosmetic role SELF-ANNOUNCE ("On it — tanking") is silent by default — a 40-bot
        // raid must not flood chat with every bot announcing itself (D12) — and speaks ONLY when the
        // master has raised `narration_verbosity` to High. The event fires only on an actual assignment
        // change, so even at High the bot speaks once per (re)assignment, never on re-eval.
        BotEvent::RoleAssigned { role } => {
            bot.assigned_role = Some(*role);
            if bot.master_guid != Some(bot.handle)
                && bot.settings.narration_verbosity
                    == crate::bot::settings::NarrationVerbosity::High
            {
                let line = if role.is_tank() {
                    "On it — tanking."
                } else if role.is_heal() {
                    "On it — healing."
                } else {
                    "On it — on DPS."
                };
                bot.interface.say(line, 0);
            }
        }
        // The raid/dungeon coordinator bound this bot to a concrete raid slot. Derive `assigned_role`
        // from the slot's role (so the gear swap + reactive BT keep working) and record the slot for the
        // boss FSM to key its tactics off. The distinct slot SELF-ANNOUNCE ("Off-tank 2" ≠ "Main tank")
        // is gated exactly like the role line above: silent by default, once-per-change at High (§5–§7 /
        // D2 / D12).
        BotEvent::SlotAssigned { slot } => {
            bot.assigned_role = Some(slot.role());
            bot.assigned_slot = Some(*slot);
            if bot.master_guid != Some(bot.handle)
                && bot.settings.narration_verbosity
                    == crate::bot::settings::NarrationVerbosity::High
            {
                bot.interface.say(&slot_narration(*slot), 0);
            }
        }
        // The dungeon coordinator's standing orders (threat gates, …) replace the previous set
        // whole; the bot's own tree reads them from `settings.coordinator` (design D1 / D5).
        BotEvent::OrdersAssigned { orders } => {
            bot.settings.coordinator = orders.clone();
        }
        // The coordinator's kill-order mark (D14). The event's icon is 1..=8; the group marker
        // slots are 0..=7.
        BotEvent::MarkTarget { target, icon } => {
            if let Some(slot) = icon.checked_sub(1) {
                bot.interface.group_set_target_icon(*target, slot);
            }
        }
        BotEvent::UseObject { go } => use_route_object(bot, *go),
        // The coordinator's paced pull (D14): the bot main tank opens on the mob it was cleared to
        // pull, the same way a `pull` order does.
        BotEvent::PullOrder { target } => {
            // A tank with no pull action to make (no ranged weapon to shoot or throw) body-pulls
            // the mob instead: it walks in and opens on it, as a tank does. It used to refuse, and
            // the coordinator asked again every few seconds for good — the live run's eleven
            // "Pulling Defias Miner" with the miner never touched. Any other refusal (too far,
            // not attackable) is said, as for a `pull` order, and the next paced pull asks again.
            if crate::commands::pull_action_unavailable(bot) {
                crate::commands::body_pull(bot, *target);
            } else if let Err(refusal) = crate::commands::begin_pull(bot, *target, false)
                && let Some(master) = bot.master_guid.filter(|&m| m != 0)
            {
                bot.interface.whisper(master, &refusal);
            }
        }
        // The ready check before the first pull / after a wipe (D12 / D14).
        BotEvent::StartReadyCheck => {
            bot.interface.start_ready_check();
        }
        // A ready check to answer: the `answer_ready_check` behaviour takes it.
        BotEvent::ReadyCheckRequested { requester } => note_ready_check(bot, *requester),
        // A coordinator call in this bot's leader voice (D12). Critical calls are spoken at every
        // verbosity (and as a raid warning where the bot may send one); tactical calls need the
        // master's verbosity at `normal` or above.
        BotEvent::Narrate { line, critical } => {
            if *critical
                || bot.settings.narration_verbosity
                    >= crate::bot::settings::NarrationVerbosity::Normal
            {
                bot.interface.group_say(line, *critical);
            }
        }
        // Active-duty gear swap: equip the named set for the new duty (the `tank` defensive set on
        // engage, the `dps` set on disengage), reusing the outfit equip path. No-op when the bot has
        // not stored that set (nothing to swap to), so a bot without a defensive kit built stays put.
        // Announced once per swap (this event fires only on a combat edge) so it reads live. (§9/D9.)
        BotEvent::GearSetSwap { set } => {
            if crate::commands::outfit::equip_named(bot, set.outfit_name())
                && bot.master_guid != Some(bot.handle)
            {
                let line = match set {
                    crate::bot::events::GearSet::Tank => "Swapping to my tank set.",
                    crate::bot::events::GearSet::Dps => "Back to my DPS set.",
                };
                bot.interface.say(line, 0);
            }
        }
        BotEvent::UnitSpellCast { .. }
        | BotEvent::AuraChanged { .. }
        | BotEvent::DamageTaken { .. }
        | BotEvent::PacketIn { .. }
        | BotEvent::PacketOut { .. } => {}
    }
}

/// Update the travel target FSM and sync its destination to the blackboard.
///
/// Called before the BT runs each tick. This handles:
/// - Checking if the current travel status should advance/expire.
/// - Writing the active destination coords to the blackboard so
///   `TravelToBlackboard` can navigate there.
/// - Clearing the blackboard when the target is no longer active.
fn update_travel_target<W: World + 'static>(bot: &mut BotState<W>, now_ms: u64) {
    use crate::travel::destination::TravelStatus;
    use crate::travel::planner;

    let pos = &bot.self_pos();
    let tt = &mut bot.travel_target;

    // Skip if no active target.
    //
    // IMPORTANT: the `TravelTarget` FSM is currently never populated — the
    // active travel system is the BT (`ChooseTravelTarget` writes the
    // blackboard destination directly, and `TravelToBlackboard`/`tick_travel`
    // owns arrival, replanning, and clearing). This sync function must NOT
    // clear the blackboard destination when the FSM is inactive: doing so wiped
    // the destination the BT set on the previous tick (this runs first each
    // tick), so the bot never kept a travel goal — `dest=none` forever — and
    // could never reach a quest objective or turn-in. Just return and let the
    // BT own the blackboard destination.
    if !tt.is_active() {
        return;
    }

    // Check arrival — are we within 5 yards of the destination?
    let at_dest = tt.destination.dist_sq_2d(pos.x, pos.y) < 25.0;

    // Advance FSM.
    tt.check_status(now_ms, at_dest);

    // Sync to blackboard based on status.
    match tt.status {
        TravelStatus::Travel => {
            // Write destination to blackboard so TravelToBlackboard picks it up.
            planner::set_travel_dest(&mut bot.blackboard, &tt.destination);
        }
        TravelStatus::Work | TravelStatus::Cooldown => {
            // Clear the movement destination — we've arrived.
            planner::clear_travel_dest(&mut bot.blackboard);
        }
        TravelStatus::Expired | TravelStatus::None => {
            // Target is done — clear everything.
            planner::clear_travel_dest(&mut bot.blackboard);
            tt.clear();
        }
        _ => {
            // Prepare/Ready — don't move yet.
        }
    }
}

/// Publish local encounter FSM state to the shared `GroupState`.
///
/// Every bot in the group writes its local encounter view. Since all bots
/// process the same events, they converge. The shared state is the
/// coordination surface — `ClaimTable` lives here, encounter phase is readable
/// by any bot without polling the local FSM of others.
///
/// Also GCs expired claims every ~5 seconds (piggybacks on a write lock
/// we're already taking).
fn sync_encounter_to_group<W: World + 'static>(bot: &mut BotState<W>, now_ms: u64) {
    let Some(group_handle) = &bot.group_state else {
        return;
    };

    // Only attempt a write lock — don't block the tick if someone else holds it.
    let Some(mut gs) = group_handle.state().try_write() else {
        return;
    };

    // Sync encounter metadata, publishing raid-wide events on transitions
    // so out-of-LOS / dormant-LOD bots don't miss phase changes or wipes.
    // Captured BEFORE the overwrite so we can compare old vs new.
    let prev_active = gs.encounter.active;
    let prev_phase = gs.encounter.phase_id;
    if let Some(enc) = &bot.encounter {
        let new_active = enc.is_active();
        let new_phase = enc.phase_id();
        gs.encounter.boss_entry = enc.boss_entry();
        gs.encounter.phase_id = new_phase;
        gs.encounter.active = new_active;
        gs.encounter_active = new_active;

        // Phase transitions inside an active encounter are interesting
        // to every bot regardless of LOD — publish on change.
        if new_active && new_phase != prev_phase {
            gs.encounter.publish_event(
                crate::engine::group_state::RaidEventKind::PhaseChange(new_phase),
                now_ms,
            );
        }
        // Active → inactive transition during a fight is a wipe (or kill).
        // We can't distinguish here without boss death info, but the
        // raid-wide reset behavior is identical, so publish Wipe.
        if prev_active && !new_active {
            gs.encounter
                .publish_event(crate::engine::group_state::RaidEventKind::Wipe, now_ms);
        }
    } else {
        gs.encounter.active = false;
        gs.encounter_active = false;
        if prev_active {
            gs.encounter
                .publish_event(crate::engine::group_state::RaidEventKind::Wipe, now_ms);
        }
    }

    // Register the tank in group coordination from the COORDINATOR'S assignment, not emergent
    // self-election: a bot is main/off tank because the per-map coordinator assigned it the TANK slot
    // (`assigned_role`, set by a `RoleAssigned` event), never merely because it runs the tank combat
    // strategy. This is the scripted-coordination law — tanking is directed, not self-elected. An
    // uncoordinated group leaves `main_tank` unset and falls back to the server group role
    // (`ctx.group_tank()` → `group_get_tank`), so DPS-assist targeting still degrades gracefully.
    if bot
        .assigned_role
        .is_some_and(playerbot_world::BotRole::is_tank)
    {
        if gs.coordination.main_tank().is_none() {
            gs.coordination.set_main_tank(bot.handle);
        } else if gs.coordination.main_tank() != Some(bot.handle)
            && !gs.coordination.off_tanks().any(|h| h == bot.handle)
        {
            gs.coordination.add_off_tank(bot.handle);
        }
    }

    // Sync paladin blessings to group coordination.
    if bot.class == crate::bot::state::PlayerClass::Paladin
        && let crate::bot::class_prefs::ClassPrefs::Paladin(ref prefs) = bot.settings.class_prefs
        && let Some(blessing) = prefs.blessing
    {
        let ranks = blessing.ranks();
        if let Some(&spell_id) = ranks.first() {
            gs.coordination.set_paladin_blessing(bot.handle, spell_id);
        }
    }

    // Sync heal priority — ensure main tank is always heal_priority[0].
    if let Some(mt) = gs.coordination.main_tank()
        && gs.coordination.heal_priority[0] != mt
    {
        gs.coordination.heal_priority.rotate_right(1);
        gs.coordination.heal_priority[0] = mt;
    }

    // Rebuild the shared EncounterAssignments roster from the current
    // group snapshot. Every bot runs this — the input (per-member
    // class + role from get_unit_snapshot) is deterministic across
    // bots, so all group members converge on the same roster without
    // further coordination.
    //
    // Cost: ~50ns per get_unit_snapshot × up-to-40 members ≈ 2µs,
    // negligible next to the belief population that already runs this
    // tick. We iterate directly instead of collecting into a Vec so
    // the rebuild consumes a zero-alloc iterator.
    {
        let gm = bot.interface.bot_group_members();
        let members = gm
            .iter()
            .copied()
            .filter(|&h| h != 0)
            .map(|h| (h, bot.interface.unit_class(h), bot.interface.unit_role(h)));
        gs.assignments.rebuild(members);
    }

    // Publish this bot's BDI desire to the group for coordination.
    gs.publish_desire(bot.handle, bot.bdi.active_desire() as u8);

    // Periodic claim GC — every 5 seconds, sweep expired claims.
    // Cheap: iterates a 32-element array.
    if now_ms.saturating_sub(gs.last_computed_ms) >= 5000 {
        gs.encounter.claims.gc(now_ms);
        gs.last_computed_ms = now_ms;
    }

    // Drain raid-wide events newer than what this bot has already seen.
    // Collect inside the lock, then drop it before mutating bot state.
    let (new_events, new_seq) = gs
        .encounter
        .drain_events_since(bot.last_seen_raid_event_seq, now_ms);
    drop(gs);

    if new_events.is_empty() {
        // Keep the high-water mark in sync even on no-op drains so a
        // wrapped sequence (>16 publishes between drains) isn't replayed.
        bot.last_seen_raid_event_seq = new_seq;
    } else {
        bot.last_seen_raid_event_seq = new_seq;
        for ev in &new_events {
            apply_raid_event(bot, ev, now_ms);
        }
    }
}

/// Fan-out side effects for a single drained raid event.
///
/// Bots that are LOD-dormant or out of LOS may never see the originating
/// snapshot transition, so this is the only path by which they learn that
/// the boss phase changed or the group wiped. Keep the per-event work tiny
/// — this runs once per event per bot per tick under the bot mutex.
fn apply_raid_event<W: World + 'static>(
    bot: &mut BotState<W>,
    ev: &crate::engine::group_state::RaidEvent,
    now_ms: u64,
) {
    use crate::encounters::EncounterEvent;
    use crate::engine::group_state::RaidEventKind;

    match ev.kind {
        RaidEventKind::Wipe => {
            // Force the local FSM into wipe handling so dormant bots
            // tear down combat-only state alongside everyone else.
            if let Some(enc) = bot.encounter.as_deref_mut() {
                enc.update(&EncounterEvent::GroupWipe, 0.0, now_ms);
            }
            bot.bdi.beliefs.encounter_active = false;
        }
        RaidEventKind::PhaseChange(_) | RaidEventKind::BossCast(_) => {
            // Mark the encounter active for desire reasoning even on a
            // dormant tier; the local FSM will catch up to the new phase
            // on its own next snapshot tick.
            bot.bdi.beliefs.encounter_active = true;
        }
        RaidEventKind::AddSpawn(_) => {
            // Pickup is brokered through `ClaimTable::AddPickup` (Gap #9);
            // the fanout itself just informs reasoning that adds exist.
            bot.bdi.beliefs.encounter_active = true;
        }
        RaidEventKind::None => {}
    }
}

/// Populate group + target beliefs from unit snapshots.
///
/// Iterates group members and calls `get_unit_snapshot()` per live member to
/// fill group-level belief fields (min HP%, injured count, dead count,
/// tank/healer alive). Also fills target HP% from the current target snapshot.
///
/// Called before `beliefs::update()` so the derived fields (`party_needs_heals`,
/// `party_needs_rez`) incorporate group data.
///
/// Cost: ~50ns per `get_unit_snapshot()` × 40 members max = ~2µs worst case.
fn populate_group_beliefs<W: World + 'static>(bot: &mut BotState<W>) {
    use playerbot_world::BotRole;

    let beliefs = &mut bot.bdi.beliefs;
    let size = bot.interface.bot_group_size() as usize;

    // Reset group fields to defaults before accumulating.
    beliefs.group_hp_min_pct = 100;
    beliefs.group_injured_count = 0;
    beliefs.group_dead_count = 0;
    beliefs.tank_alive = false;
    beliefs.healer_alive = false;
    beliefs.tank_hp_pct = 100;

    if size > 0 {
        for &h in &bot.interface.bot_group_members() {
            if h == 0 || h == bot.handle {
                continue;
            }

            if !bot.interface.unit_is_alive(h) {
                beliefs.group_dead_count = beliefs.group_dead_count.saturating_add(1);
                continue;
            }

            let hp_pct = if bot.interface.unit_max_health(h) > 0 {
                ((u64::from(bot.interface.unit_health(h)) * 100)
                    / u64::from(bot.interface.unit_max_health(h)))
                .min(100) as u8
            } else {
                0
            };

            if hp_pct < beliefs.group_hp_min_pct {
                beliefs.group_hp_min_pct = hp_pct;
            }
            if hp_pct < 80 {
                beliefs.group_injured_count = beliefs.group_injured_count.saturating_add(1);
            }

            let role = BotRole(bot.interface.unit_role(h));
            if role.is_tank() {
                beliefs.tank_alive = true;
                if hp_pct < beliefs.tank_hp_pct {
                    beliefs.tank_hp_pct = hp_pct;
                }
            }
            if role.is_heal() {
                beliefs.healer_alive = true;
            }
        }
    }

    // Target HP (read live).
    let target = bot.interface.unit_current_target(bot.handle);
    if target != 0 {
        beliefs.target_hp_pct = if bot.interface.unit_max_health(target) > 0 {
            ((u64::from(bot.interface.unit_health(target)) * 100)
                / u64::from(bot.interface.unit_max_health(target)))
            .min(100) as u8
        } else {
            0
        };
    } else {
        beliefs.target_hp_pct = 0;
    }
}

/// Actions to perform when leaving an FSM state.
fn on_fsm_exit<W: World + 'static>(bot: &mut BotState<W>, prev: ActiveFsm) {
    match prev {
        ActiveFsm::Combat => {
            // Leaving combat: clear combat-only blackboard keys and
            // transient targeting state so the bot returns to Follow.
            use crate::engine::blackboard::Key;
            bot.blackboard.clear(Key::LastAttackTarget);
            crate::combat::pull::end_pull(&mut bot.interface, &mut bot.blackboard);
            bot.settings.focus_target = None;

            // Clear heal target tracking so stale assignments don't
            // persist into the next combat.
            if bot.role.is_heal()
                && let Some(ref gh) = bot.group_state
                && let Some(mut gs) = gh.state().try_write()
            {
                gs.clear_heal_target(bot.handle);
            }

            // Cancel feign death if the hunter is still lying down.
            // Feign death applies an aura that persists until manually
            // cancelled — without this the hunter stays "dead" forever.
            if bot.class == crate::bot::state::PlayerClass::Hunter {
                use crate::data::spells::vanilla::hunter::FEIGN_DEATH;
                if bot.interface.has_aura(bot.handle, FEIGN_DEATH) {
                    bot.interface.remove_aura(FEIGN_DEATH);
                }
            }
        }
        ActiveFsm::Dead | ActiveFsm::World => {}
    }
}

/// Actions to perform when entering an FSM state.
/// In the Combat FSM, stop a walk left over from out of combat — a travel / quest-spot leg, an
/// errand, a loot run (class [`MoveClass::Loot`] or below) — when nothing in the fight asked for
/// movement this tick, or only such a walk did.
///
/// The combat tree moves the bot only when it has to (a caster in range of its target stands and
/// casts, so it issues nothing), and the movement arbiter keeps the committed goal: the leg the bot
/// was walking when it was jumped carried on under it. The live capture: a priest attacked on its
/// way to a quest spot "fought" for twenty seconds while still walking its 230-yard leg, every cast
/// cut short by the movement, and lost half its health; another walked on at 2 yards a tick while a
/// Kobold Miner hit it. upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp
/// `PlayerbotAI::CastSpell` (`StopMoving()` before every cast) — and the travel actions belong to the
/// non-combat engine, which stops running the moment the combat engine takes over.
fn halt_errand_walk_in_combat<W: World + 'static>(bot: &mut BotState<W>) {
    use playerbot_world::MoveClass;
    if bot.self_on_taxi() {
        return;
    }
    let moving = bot.self_is_moving();
    let Some(arbiter) = bot.interface.movement_arbiter() else {
        return;
    };
    let errand = |class: MoveClass| class <= MoveClass::Loot;
    if arbiter.pending().is_some_and(|req| !errand(req.class)) {
        return; // the fight moves the bot itself this tick.
    }
    let walking_an_errand = arbiter
        .committed()
        .is_some_and(|c| errand(c.class) && !matches!(c.goal, playerbot_world::MoveGoal::Stop));
    let errand_pending = arbiter.pending().is_some();
    if (!moving || !walking_an_errand) && !errand_pending {
        return;
    }
    let prev = bot.interface.movement_set_class(MoveClass::Combat);
    bot.interface.stop_moving();
    bot.interface.movement_set_class(prev);
}

fn on_fsm_enter<W: World + 'static>(bot: &mut BotState<W>, new: ActiveFsm) {
    use crate::engine::blackboard::{Key, Value};
    match new {
        ActiveFsm::Combat => {
            // Entering combat cancels any active drink/eat aura: clear the meal/consume throttle
            // so the bot can drink again immediately once combat ends.
            bot.blackboard.clear(Key::MealSeated);
            bot.blackboard.clear(Key::LastConsumeMs);
            // Entering combat: release any stale heal claims so we start fresh.
            if let Some(ref gh) = bot.group_state
                && let Some(mut gs) = gh.state().try_write()
            {
                gs.encounter.claims.release_all(bot.handle);
            }
        }
        ActiveFsm::Dead => {
            // The death edge: a free/random bot that dies on its own (no human master, not in a
            // battleground) bumps its death count. upstream: `PlayerbotAI::OnDeath`.
            let count = bot.blackboard.get_u32(Key::DeathCount).unwrap_or(0);
            let next = death_count_after_death(
                count,
                bot.interface.is_in_battleground(),
                bot.interface.factory_has_real_player_master(),
            );
            bot.blackboard.set(Key::DeathCount, Value::U32(next));
            // Silvermoon recovery counts the same free-bot deaths (rolling hour, not reset on XP).
            if next != count {
                bot.recovery.note_death(bot.server_time_ms);
                if bot.interface.bot_died_to_player() {
                    recovery_pvp_death(bot);
                }
            }
            // A dead bot has no target. The selection outlives the death — it was the mob that
            // killed it — and a selected, attackable mob holds the Combat FSM, so the revived bot
            // went straight back for its killer (the live capture: a level-1 bot reclaimed its
            // corpse and chased the level-5 Mangy Wolf it had died to). upstream:
            // `PlayerbotAI::OnDeath` resets "current target", "pull target" and "attack target".
            if bot.self_current_target() != 0 {
                let _ = bot.interface.select_target(0);
            }
            bot.settings.focus_target = None;
        }
        ActiveFsm::World => {
            // The revive edge (Dead → World). Clear the death timestamp so the next death re-stamps a
            // FRESH one (`RecordDeathTime` only sets it when unset) and the dead-time gates in
            // `ShouldSpiritHealer` measure THIS death, not a stale one. Only `AcceptResurrect` cleared
            // it before, so a bot that spirit-healed / reclaimed kept a stale timestamp — every later
            // death then looked "long dead" and force-spirit-healed instead of corpse-running.
            bot.blackboard.clear(Key::DeathTimestampMs);
        }
    }
}

/// How far the death-loop rescue looks for an easier area.
const RESCUE_RANGE: f32 = 5_000.0;
/// The rescue's destination is at least this far from where the bot keeps dying.
const RESCUE_MIN_YARDS: f32 = crate::bot::recovery::AVOID_RADIUS;

/// Silvermoon's death-loop rescue: a free bot of level 6 or more that died five times within the
/// hour is moved, as soon as it is alive (in combat or not), to an area fitted four levels below its own, and its
/// death count starts over. Walking out was not enough: Brohvynlu (level 25, Arathi Highlands) was
/// resurrected by the spirit healer beside the Highland Striders that killed him, ran back into
/// them, and died 52 times in 20 minutes with his hearthstone on cooldown. Not for a bot with a
/// human master, in a group, a battleground or an instance. It does not wait for the bot to leave
/// combat: a looping bot is attacked again the moment it revives beside its killers, so it was
/// almost never out of combat while alive (Wobblyhammer died 374 times in the Wetlands in four
/// hours and was never rescued); the teleport is what ends that fight.
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` (the death-loop rescue:
/// `SilvermoonRecentDeaths(bot, HOUR) >= 5` → `SilvermoonClearDeaths`, `SilvermoonMarkStruggling`,
/// `SilvermoonHubTeleport` or `RandomTeleportForLevel`)
fn death_loop_rescue<W: World + 'static>(bot: &mut BotState<W>) {
    // Random bots only, as the too-high and outlevelled moves: a player's own character in auto
    // mode is never teleported or given free gear.
    if !bot.interface.factory_is_random_bot()
        || bot.interface.self_is_owned_character()
        || bot.recovery.deaths_last_hour() < crate::bot::recovery::DEATH_LOOP_DEATHS
        || bot.self_level() < 6
        || !bot.self_is_alive()
        || bot.self_on_taxi()
        || bot.group_size() > 1
        || bot.interface.factory_has_real_player_master()
        || bot.interface.is_in_battleground()
        || !bot.interface.bot_is_overworld()
    {
        return;
    }
    let Some(dest) = rescue_dest(bot) else {
        return;
    };
    let from_zone = bot.interface.bot_zone_id();
    let from_pos = bot.self_pos();
    tracing::info!(
        bot = bot.interface.factory_bot_guid_low(),
        deaths = bot.recovery.deaths_last_hour(),
        level = bot.self_level(),
        from_zone,
        to_x = dest.x,
        to_y = dest.y,
        "silvermoon recovery: death-loop rescue, moving the bot to an easier area"
    );
    if bot
        .interface
        .teleport_to(dest.map_id, dest.x, dest.y, dest.z, 0.0)
    {
        bot.recovery.clear_deaths();
        bot.recovery.avoid_zone_for_rescue(
            bot.server_time_ms,
            from_zone,
            from_pos.map_id,
            from_pos.x,
            from_pos.y,
        );
        // Mend its gear for free: a looping bot is nearly always broke with every piece at zero
        // durability (Dec 10 2026: 402 broken-gear bots, 633 under 1 silver), so the easier area
        // alone left it fighting with no armour or weapon damage and it soon looped again. The
        // player's own call (S, Dec 10: "free repair for death looping bots"); upstream gets the
        // same from `RandomPlayerbotMgr::Refresh` on its random teleport. Deliberately not gated on
        // the `repair` bot cheat like the login repair: the live `RndBotCheats` default
        // (`taxi,item,breath`) leaves that bit off, which would switch this repair off too.
        let mended = bot.interface.factory_repair_all_free();
        tracing::info!(
            bot = bot.interface.factory_bot_guid_low(),
            mended,
            "silvermoon recovery: death-loop rescue repaired the bot's gear for free"
        );
        crate::behaviours::free_time::quest_hub::clear_spot_keys(&mut bot.blackboard);
        crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
        bot.travel_target.clear();
    }
}

/// How often (ms) the "area far too high" rescue looks. upstream: `silvermoon_too_high`, 3 minutes.
const TOO_HIGH_CHECK_MS: u64 = 3 * 60 * 1_000;
/// An area this many levels or more above the bot is far too dangerous for it. upstream:
/// `player->GetLevel() + 4 < areaLevel`.
const TOO_HIGH_LEVELS: i32 = 4;

/// Silvermoon's reverse of the outlevelled-zone move: a free random bot (alive or dead) standing in
/// an area more than four levels above it — wandered in, or followed a quest too far — dies over and
/// over, so every three minutes it is looked at and, if so, revived if need be and moved to the
/// death-loop rescue's easier area. Not for a bot with a human master, in a group (upstream leaves
/// a bot alone when a groupmate is strong enough for the area; grouped bots are left alone here),
/// on a taxi, in a battleground or an instance.
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` ("is in area %u (level %d), far too
/// dangerous, moving it": `ResurrectPlayer`, `SilvermoonHubTeleport` or `RandomTeleportForLevel`)
fn too_high_rescue<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::engine::blackboard::{Key, Value};
    let now = bot.server_time_ms;
    if bot
        .blackboard
        .get_u64(Key::TooHighCheckMs)
        .is_some_and(|at| now.saturating_sub(at) < TOO_HIGH_CHECK_MS)
    {
        return;
    }
    bot.blackboard.set(Key::TooHighCheckMs, Value::U64(now));
    if !bot.interface.factory_is_random_bot()
        || bot.interface.self_is_owned_character()
        || bot.interface.factory_has_real_player_master()
        || bot.group_size() > 1
        || bot.self_on_taxi()
        || bot.interface.is_in_battleground()
        || !bot.interface.bot_is_overworld()
    {
        return;
    }
    let (level, area_level) = (i32::from(bot.self_level()), bot.interface.bot_area_level());
    if area_level <= 0 || level + TOO_HIGH_LEVELS >= area_level {
        return;
    }
    let Some(dest) = rescue_dest(bot) else {
        return;
    };
    let alive = bot.self_is_alive();
    tracing::info!(
        bot = bot.interface.factory_bot_guid_low(),
        level,
        area_level,
        alive,
        to_x = dest.x,
        to_y = dest.y,
        "silvermoon recovery: area far too dangerous, moving the bot"
    );
    if !alive {
        bot.interface.bot_resurrect_full();
        bot.blackboard.clear(Key::DeathTimestampMs);
    }
    if bot
        .interface
        .teleport_to(dest.map_id, dest.x, dest.y, dest.z, 0.0)
    {
        crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
        bot.travel_target.clear();
    }
}

/// How often (ms) the outlevelled-area move looks, before the per-bot spread. upstream:
/// `silvermoon_level_zone`, 45–90 minutes (15–25 for a faction's front-runners).
const OUTLEVELLED_CHECK_MS: u64 = 30 * 60 * 1_000;
/// A bot more than this many levels above its area has outlevelled it. upstream: the `margin` of
/// the level-zone check (5; 3 for front-runners).
const OUTLEVELLED_LEVELS: i32 = 5;
/// Mobs worth XP within this many yards keep an outlevelled bot where it is. upstream: the
/// `AnyUnitInObjectRangeCheck(player, 120.0f)` of the level-zone check.
const WORTHWHILE_RANGE: f32 = 120.0;
/// This many mobs worth XP nearby (3 below the bot to 2 above) keep it there: an area's level is
/// often its town's (Lakeshire 15) while the zone's mobs run higher. upstream: `worthwhile >= 5`.
const WORTHWHILE_MOBS: usize = 5;

/// Silvermoon's level-appropriate zones: a free random bot standing in an area more than five
/// levels below it, with fewer than five mobs worth XP around, is moved to an area fitted to its
/// level. Without it bots kept questing and grinding grey mobs in zones they had long outlevelled
/// (no XP, little money) — the C++ bots levelled 600–1,900 times a day with this move in place,
/// the Rust ones under 200. Checked every half hour or so (spread by bot), alive, out of combat,
/// solo, masterless, overworld, level 6 and up.
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonProcessBot]` ("outleveled
/// area %u (level %d), teleporting it to a level-appropriate zone": `SilvermoonHubTeleport` or
/// `RandomTeleportForLevel`)
fn outlevelled_move<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::engine::blackboard::{Key, Value};
    let now = bot.server_time_ms;
    // Spread the checks so bots logged in together are not all looked at on the same tick.
    let interval = OUTLEVELLED_CHECK_MS + (bot.handle % 15) * 60 * 1_000;
    match bot.blackboard.get_u64(Key::OutlevelledCheckMs) {
        Some(at) if now.saturating_sub(at) < interval => return,
        Some(_) => {}
        None => {
            // The first look comes one interval after login: a bot that just logged in or was
            // just moved has had no time to find work where it stands.
            bot.blackboard.set(Key::OutlevelledCheckMs, Value::U64(now));
            return;
        }
    }
    bot.blackboard.set(Key::OutlevelledCheckMs, Value::U64(now));
    if !bot.interface.factory_is_random_bot()
        || bot.interface.self_is_owned_character()
        || bot.interface.factory_has_real_player_master()
        || bot.group_size() > 1
        || bot.self_level() < 6
        || !bot.self_is_alive()
        || bot.self_in_combat()
        || bot.self_on_taxi()
        || bot.interface.is_in_battleground()
        || !bot.interface.bot_is_overworld()
        || bot.interface.is_in_capital()
        || crate::bot::policy::broke_with_broken_gear(&bot.interface, &bot.blackboard, now)
    {
        return;
    }
    let (level, area_level) = (i32::from(bot.self_level()), bot.interface.bot_area_level());
    if area_level <= 0 || level <= area_level + OUTLEVELLED_LEVELS {
        return;
    }
    let worthwhile = bot
        .interface
        .get_nearby_units(WORTHWHILE_RANGE, true)
        .iter()
        .filter(|&&unit| {
            let mob = i32::from(bot.interface.unit_level(unit));
            bot.interface.unit_is_alive(unit) && mob >= level - 3 && mob <= level + 2
        })
        .count();
    if worthwhile >= WORTHWHILE_MOBS {
        return;
    }
    let Some(dest) = level_dest(bot) else {
        return;
    };
    tracing::info!(
        bot = bot.interface.factory_bot_guid_low(),
        level,
        area_level,
        to_x = dest.x,
        to_y = dest.y,
        "silvermoon: bot outlevelled its area, moving it to a level-appropriate one"
    );
    if bot
        .interface
        .teleport_to(dest.map_id, dest.x, dest.y, dest.z, 0.0)
    {
        crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
        bot.travel_target.clear();
    }
}

/// A questing or grinding area fitted to the bot's own level (less any struggling drop), on its map
/// and at least [`RESCUE_MIN_YARDS`] away, rotated across the candidates by bot and time.
fn level_dest<W: World + 'static>(bot: &BotState<W>) -> Option<playerbot_world::BotTravelDest> {
    use crate::engine::blackboard::Key;
    use crate::travel::destination::TravelPurpose;
    let here = bot.self_pos();
    let drop = bot
        .blackboard
        .get_u32(Key::StruggleLevelDrop)
        .and_then(|d| u8::try_from(d).ok())
        .unwrap_or(0);
    let level = bot.self_level().saturating_sub(drop).max(1);
    let pool: Vec<playerbot_world::BotTravelDest> = bot
        .interface
        .find_travel_dests_at_level(
            (TravelPurpose::GRIND | TravelPurpose::QUEST_ALL_OBJ).bits(),
            RESCUE_RANGE,
            50,
            level,
        )
        .iter()
        .copied()
        .filter(|d| {
            d.map_id == here.map_id && (d.x - here.x).hypot(d.y - here.y) >= RESCUE_MIN_YARDS
        })
        .collect();
    if pool.is_empty() {
        return None;
    }
    let idx = usize::try_from((bot.handle ^ bot.server_time_ms) % (pool.len() as u64)).unwrap_or(0);
    pool.get(idx).copied()
}

/// Where a death-loop rescue lands. A bot with a pressing town need goes to the nearest NPC who
/// serves it (failing gear it can pay to mend: a repairer; full bags: a vendor): put in an easier area instead, it walked straight back to the town by
/// the mobs that killed it to mend its gear (Brohvynlu, rescued three times in seven minutes to
/// the same Arathi grind spot, each time walked by his repair errand to Refuge Pointe through the
/// Highland Striders and died there again within half a minute). Otherwise an area fitted four
/// levels below its own, away from the death spot.
fn rescue_dest<W: World + 'static>(bot: &BotState<W>) -> Option<playerbot_world::BotTravelDest> {
    use crate::engine::blackboard::Key;
    use crate::travel::destination::TravelPurpose;
    /// Prefer a rescue area at least 1,500 yd away (genuinely different subzone/zone) so a bot
    /// dying in a hot zone doesn't ping-pong 600 yd back and forth across the same lethal area.
    const RESCUE_PREFER_MIN_YARDS: f32 = 1_500.0;
    let here = bot.self_pos();
    let same_map = |d: &playerbot_world::BotTravelDest| d.map_id == here.map_id;
    let distance = |d: &playerbot_world::BotTravelDest| (d.x - here.x).hypot(d.y - here.y);
    if crate::bot::policy::has_pressing_town_need(bot) {
        let purpose = if crate::bot::policy::gear_failing(&bot.interface)
            && crate::bot::policy::can_repair(&bot.interface, &bot.blackboard, bot.server_time_ms)
        {
            TravelPurpose::REPAIR
        } else {
            TravelPurpose::VENDOR
        };
        let repairers = bot
            .interface
            .find_travel_dests(purpose.bits(), RESCUE_RANGE, 20);
        if let Some(repairer) = repairers
            .iter()
            .copied()
            .filter(same_map)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        {
            return Some(repairer);
        }
    }
    // Fall back to `RESCUE_MIN_YARDS` (600 yd) when nothing farther is indexed, and rotate across
    // qualifying candidates instead of deterministically picking the single closest spot.
    // A broke bot with broken gear needs its own, bigger step down (`StruggleLevelDrop`, 5): four
    // levels down kept Jeahko (level 34, gear broken, 99 copper) in Desolace among the Carrion
    // Horrors that killed him 92 times in under two hours, rescued 19 times (Dec 6).
    let broke_broken = crate::bot::policy::broke_with_broken_gear(
        &bot.interface,
        &bot.blackboard,
        bot.server_time_ms,
    );
    let drop = bot
        .blackboard
        .get_u32(Key::StruggleLevelDrop)
        .and_then(|d| u8::try_from(d).ok())
        .unwrap_or(0)
        .max(if broke_broken {
            6
        } else {
            crate::bot::recovery::STRUGGLE_LEVEL_DROP
        });
    let level = bot.self_level().saturating_sub(drop).max(1);
    let search_range = if broke_broken { 5_000.0 } else { RESCUE_RANGE };
    let pick_from =
        |candidates: &[playerbot_world::BotTravelDest]| -> Option<playerbot_world::BotTravelDest> {
            let far: Vec<playerbot_world::BotTravelDest> = candidates
                .iter()
                .copied()
                .filter(|d| same_map(d) && distance(d) >= RESCUE_PREFER_MIN_YARDS)
                .collect();
            let pool: Vec<playerbot_world::BotTravelDest> = if far.is_empty() {
                candidates
                    .iter()
                    .copied()
                    .filter(|d| same_map(d) && distance(d) >= RESCUE_MIN_YARDS)
                    .collect()
            } else {
                far
            };
            if pool.is_empty() {
                return None;
            }
            let idx = usize::try_from((bot.handle ^ bot.server_time_ms) % (pool.len() as u64))
                .unwrap_or(0);
            pool.get(idx).copied()
        };
    // Prefer a safe friendly hub (quest giver or inn) at the easier level so a dying bot is never
    // teleported directly onto a hostile mob spawn point (e.g. Wariia landing on Bluegill Murlocs).
    let safe_hubs = bot.interface.find_travel_dests_at_level(
        (TravelPurpose::QUEST_GIVER | TravelPurpose::INN).bits(),
        search_range,
        100,
        level,
    );
    if let Some(hub) = pick_from(&safe_hubs) {
        return Some(hub);
    }
    let candidates = bot.interface.find_travel_dests_at_level(
        (TravelPurpose::GRIND | TravelPurpose::QUEST_ALL_OBJ).bits(),
        search_range,
        100,
        level,
    );
    pick_from(&candidates)
}

/// Silvermoon recovery: feed the rolling death/money window, publish the struggling level drop for
/// the travel chooser, and on the start of a struggle drop the current travel leg so the chooser
/// re-picks with the easier level right away.
/// upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonRecoveryTick]`
fn recovery_tick<W: World + 'static>(bot: &mut BotState<W>) {
    // Silvermoon no-freebies broken-gear recovery: a bot with at least one completely broken
    // equipped piece (0 durability) that cannot afford a repair steps down 5 levels to green mobs
    // it can still kill to earn real silver and vendor trash until it can pay for its own repair.
    // Not 7: seven down is grey for a level 30 (no XP at all), and 538 of 1,852 bots were held
    // there on Dec 6. upstream: greenbots `GoalScorer.cpp` (careful mode: green mobs, 3+ levels
    // below the bot and still giving XP).
    const BROKEN_GEAR_LEVEL_DROP: u8 = 5;
    use crate::engine::blackboard::{Key, Value};
    let now = bot.server_time_ms;
    let money = bot.interface.bot_get_money();
    let reserve = bot.interface.bot_max_repair_cost();
    if bot.recovery.tick(now, money, reserve) {
        tracing::info!(
            bot = bot.interface.factory_bot_guid_low(),
            deaths = bot.recovery.deaths_last_hour(),
            level = bot.interface.unit_level(bot.handle),
            "silvermoon recovery: bot is struggling, aiming for easier zones"
        );
        crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
        bot.travel_target.clear();
        // Remember where the struggle began, for the struggle hearth (`struggle_hearth.rs`).
        let pos = bot.interface.unit_position(bot.handle);
        bot.blackboard
            .set(Key::StruggleStartPos, Value::Vec3(pos.x, pos.y, pos.z));
        bot.blackboard
            .set(Key::StruggleStartMap, Value::U32(pos.map_id));
        bot.blackboard.clear(Key::StruggleHearthTryMs);
    }
    death_loop_rescue(bot);
    too_high_rescue(bot);
    outlevelled_move(bot);
    let broke_broken_gear =
        crate::bot::policy::broke_with_broken_gear(&bot.interface, &bot.blackboard, now);
    // Silvermoon: the moment a bot goes broke with broken gear, it marks where that happened, so
    // `struggle_hearth` takes it home to its inn (vendors, a repairer, easy mobs nearby) instead of
    // fighting on bare-fisted where it broke — the Wetlands L30s dying to L24 Skeletons, Dec 6.
    if broke_broken_gear
        && bot.blackboard.get_u32(Key::StruggleLevelDrop).is_none()
        && !bot.interface.factory_has_real_player_master()
        && !bot.interface.self_is_owned_character()
        && !bot.interface.is_in_battleground()
        && bot.interface.bot_is_overworld()
    {
        let pos = bot.interface.unit_position(bot.handle);
        bot.blackboard
            .set(Key::StruggleStartPos, Value::Vec3(pos.x, pos.y, pos.z));
        bot.blackboard
            .set(Key::StruggleStartMap, Value::U32(pos.map_id));
        bot.blackboard.clear(Key::StruggleHearthTryMs);
    }
    let level_drop = bot.recovery.level_drop(now).max(if broke_broken_gear {
        BROKEN_GEAR_LEVEL_DROP
    } else {
        0
    });
    match level_drop {
        0 => bot.blackboard.clear(Key::StruggleLevelDrop),
        drop => bot
            .blackboard
            .set(Key::StruggleLevelDrop, Value::U32(u32::from(drop))),
    }
    // Publish the avoided zone (and its two latest death spots) for the travel chooser and the hearth.
    match bot.recovery.avoided(now) {
        Some(avoid) => {
            bot.blackboard.set(Key::AvoidZone, Value::U32(avoid.zone));
            bot.blackboard.set(Key::AvoidMap, Value::U32(avoid.map));
            let mut spots = avoid.spots.iter().rev();
            for key in [Key::AvoidSpot1, Key::AvoidSpot2] {
                match spots.next() {
                    Some(&(x, y)) => bot.blackboard.set(key, Value::Vec3(x, y, 0.0)),
                    None => bot.blackboard.clear(key),
                }
            }
        }
        None => {
            for key in [
                Key::AvoidZone,
                Key::AvoidMap,
                Key::AvoidSpot1,
                Key::AvoidSpot2,
            ] {
                bot.blackboard.clear(key);
            }
        }
    }
}

/// Silvermoon world `PvP` avoidance: note a death to players, and on the second in a zone within 30
/// minutes start avoiding that zone for an hour (drop the current destination; the travel chooser
/// and the struggle hearth read the avoidance from the blackboard, see [`recovery_tick`]).
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` (the "died to players twice in zone
/// %u within 30 minutes, avoiding it for an hour" branch) and `TravelNode.cpp` `[SilvermoonNotePvpDeath]`
fn recovery_pvp_death<W: World + 'static>(bot: &mut BotState<W>) {
    let now = bot.server_time_ms;
    let zone = bot.interface.bot_zone_id();
    let pos = bot.interface.unit_position(bot.handle);
    if bot
        .recovery
        .note_pvp_death(now, zone, pos.map_id, pos.x, pos.y)
    {
        tracing::info!(
            bot = bot.interface.factory_bot_guid_low(),
            zone,
            "silvermoon recovery: died to players twice in this zone within 30 minutes, avoiding it for an hour"
        );
        crate::travel::planner::clear_travel_dest(&mut bot.blackboard);
        bot.travel_target.clear();
    }
}

/// The ammo restock for [`BotEvent::RangedAmmoLow`]. Silvermoon: the restock is a free grant, so it
/// needs the `item` cheat (off by default); without it the bot buys ammo like a player.
fn restock_ammo<W: World + 'static>(
    bot: &mut BotState<W>,
    item: playerbot_world::ItemId,
    quantity: u32,
    load_as_ammo: bool,
) {
    if bot.interface.bot_cheat_mask() & crate::factory::BOT_CHEAT_ITEM == 0 {
        return;
    }
    bot.interface.inventory_add_item(item, quantity);
    if load_as_ammo {
        bot.interface.bot_set_ammo(item.raw());
    }
}

/// The death count after a death edge: a free/random bot dying on its own (not in a battleground,
/// no human master) bumps the count; otherwise it is unchanged. upstream: the
/// `!HasActivePlayerMaster() && !InBattleGround()` guard of `PlayerbotAI::OnDeath`.
fn death_count_after_death(count: u32, in_battleground: bool, has_player_master: bool) -> u32 {
    if in_battleground || has_player_master {
        count
    } else {
        count.saturating_add(1)
    }
}

/// The death count after observing this tick's progress signals: it resets to 0 on any XP change (a
/// gain, or the wrap on level-up) and drops by one per new honorable kill. `last_xp` / `last_hk` are
/// the previous observations (`None` = first tick → no change, just seed). upstream: `XpGainAction`
/// (reset) + `HonorGainAction` (decrement) on the `"death count"` AI value.
fn death_count_after_progress(
    count: u32,
    last_xp: Option<u32>,
    xp: u32,
    last_hk: Option<u32>,
    honorable_kills: u32,
) -> u32 {
    let mut count = count;
    if matches!(last_xp, Some(last) if last != xp) {
        count = 0;
    }
    if let Some(last) = last_hk
        && honorable_kills > last
    {
        count = count.saturating_sub(honorable_kills - last);
    }
    count
}

/// Update the death-count progress signals each tick (see [`death_count_after_progress`]), storing
/// this tick's XP / honorable-kill observations so the next tick can diff against them.
fn track_death_count<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::engine::blackboard::{Key, Value};
    let xp = bot.interface.bot_xp();
    let kills = bot.interface.bot_honorable_kills();
    let last_xp = bot.blackboard.get_u32(Key::LastSeenXp);
    let last_kills = bot.blackboard.get_u32(Key::LastHonorKills);
    let count = bot.blackboard.get_u32(Key::DeathCount).unwrap_or(0);
    let next = death_count_after_progress(count, last_xp, xp, last_kills, kills);
    if next != count {
        bot.blackboard.set(Key::DeathCount, Value::U32(next));
    }
    // Stamp the last-change time for the progress-staleness ("no XP/honor for 15 min") gate: seed on
    // first observation, re-stamp on every change. upstream: `ExperienceValue::LastChangeDelay`.
    let now = bot.server_time_ms;
    if bot.blackboard.get_u64(Key::LastXpChangeMs).is_none()
        || matches!(last_xp, Some(prev) if prev != xp)
    {
        bot.blackboard.set(Key::LastXpChangeMs, Value::U64(now));
    }
    if bot.blackboard.get_u64(Key::LastHonorChangeMs).is_none()
        || matches!(last_kills, Some(prev) if prev != kills)
    {
        bot.blackboard.set(Key::LastHonorChangeMs, Value::U64(now));
    }
    bot.blackboard.set(Key::LastSeenXp, Value::U32(xp));
    bot.blackboard.set(Key::LastHonorKills, Value::U32(kills));
}

/// Push structured state updates to subscribed addons.
///
/// Called every ~2 seconds when any subscriptions exist. Each category
/// is only sent if at least one player is subscribed to it.
fn push_addon_state<W: World + 'static>(bot: &mut BotState<W>, _now_ms: u64) {
    use crate::commands::protocol::{StateCategory, format_state_update};

    let subs = &bot.addon_subs;

    // FSM state
    if subs.has_subscribers(StateCategory::Fsm) {
        let fsm_str = format!("{:?}", bot.active_fsm);
        let sub_str = bot
            .blackboard
            .get_u32(crate::engine::blackboard::Key::WorldSubState)
            .map_or("n/a", |v| match v {
                0 => "Follow",
                1 => "Grind",
                2 => "Quest",
                3 => "Rest",
                4 => "Guard",
                5 => "Rpg",
                6 => "Stay",
                7 => "Bg",
                8 => "Travel",
                _ => "?",
            });
        let msg = format_state_update(StateCategory::Fsm, &[("state", &fsm_str), ("sub", sub_str)]);
        for guid in subs.subscribers(StateCategory::Fsm) {
            bot.interface.tell_addon(guid, &msg);
        }
    }

    // Vitals
    if subs.has_subscribers(StateCategory::Vitals) {
        let hp = format!(
            "{:.0}",
            crate::num::f32_from_u32(bot.self_health())
                / crate::num::f32_from_u32(bot.self_max_health().max(1))
                * 100.0
        );
        let mp = format!(
            "{:.0}",
            crate::num::f32_from_u32(bot.self_mana())
                / crate::num::f32_from_u32(bot.self_max_mana().max(1))
                * 100.0
        );
        let msg = format_state_update(StateCategory::Vitals, &[("hp", &hp), ("mp", &mp)]);
        for guid in subs.subscribers(StateCategory::Vitals) {
            bot.interface.tell_addon(guid, &msg);
        }
    }

    // Encounter
    if subs.has_subscribers(StateCategory::Encounter) {
        let (boss, phase, active) = bot.encounter.as_ref().map_or_else(
            || ("0".to_string(), "0".to_string(), "0"),
            |enc| {
                (
                    enc.boss_entry().to_string(),
                    enc.phase_id().to_string(),
                    if enc.is_active() { "1" } else { "0" },
                )
            },
        );
        let msg = format_state_update(
            StateCategory::Encounter,
            &[("boss", &boss), ("phase", &phase), ("active", active)],
        );
        for guid in subs.subscribers(StateCategory::Encounter) {
            bot.interface.tell_addon(guid, &msg);
        }
    }

    // BT path (only a traced tick records one — `bot-debug` builds)
    #[cfg(feature = "bot-debug")]
    if subs.has_subscribers(StateCategory::BtPath) && !bot.last_bt_path.is_empty() {
        let msg = format_state_update(StateCategory::BtPath, &[("path", &bot.last_bt_path)]);
        for guid in subs.subscribers(StateCategory::BtPath) {
            bot.interface.tell_addon(guid, &msg);
        }
    }
}

#[cfg(test)]
mod combat_engagement_tests {
    use super::combat_engagement;

    /// The wedge: the server's out-of-combat deadline says "in combat", but nothing is attacking
    /// the bot, the policy picked no focus, and the bot is swinging at nothing. The lingering flag
    /// is not an input here, so the FSM releases to the World tree instead of holding the bot in a
    /// combat tree that has no work — a bot frozen in place for up to 15 s, watched live.
    #[test]
    fn a_lingering_combat_flag_with_nothing_to_fight_is_not_an_engagement() {
        assert!(!combat_engagement(false, false, false));
    }

    /// Each of the three real reasons to be fighting holds the Combat FSM on its own. The victim
    /// term is what keeps a fight from flapping out of combat on a tick where the attacker scan
    /// (throttled to `attacker_refresh_ms`) has not been refreshed yet.
    #[test]
    fn an_attacker_a_focus_or_a_victim_each_count() {
        assert!(combat_engagement(true, false, false));
        assert!(combat_engagement(false, true, false));
        assert!(combat_engagement(false, false, true));
    }
}

#[cfg(test)]
mod attacker_list_tests {
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use playerbot_world::{BotPosition, MockUnit, MockWorld};

    const MOB: playerbot_world::UnitHandle = 400;

    /// The live flight: a priest at 90% health ran "outnumbered" from a live Kobold Miner and the
    /// one it had just killed, still listed between two attacker scans. A mob that dies drops out
    /// of the bot's attackers on the very next tick, not at the next scan.
    #[test]
    fn a_mob_killed_between_attacker_scans_is_no_longer_an_attacker() {
        let mut world = MockWorld::default();
        world.with_state(|s| {
            s.world_snap.self_ = MockUnit {
                is_alive: true,
                level: 10,
                health: 200,
                max_health: 200,
                pos: BotPosition::default(),
                ..MockUnit::default()
            };
            s.world_snap.server_time_ms = 10_000;
            s.units.insert(
                MOB,
                MockUnit {
                    is_alive: true,
                    level: 10,
                    health: 100,
                    max_health: 100,
                    ..MockUnit::default()
                },
            );
            s.attackers = vec![MOB];
        });
        let mut bot =
            crate::bot::init::create_bot(1, world, PlayerClass::Priest, PlayerSpec::PriestHoly);
        bot.interface.tick(100);
        super::tick(&mut bot, 100, false);
        assert_eq!(bot.attackers, vec![MOB], "the scan lists the live attacker");

        // The mob dies; the world's scan would drop it, but the next scan is not due for a while.
        bot.interface.with_state(|s| {
            if let Some(mob) = s.units.get_mut(&MOB) {
                mob.is_alive = false;
                mob.health = 0;
            }
        });
        bot.interface.tick(100);
        super::tick(&mut bot, 100, false);
        assert!(bot.attackers.is_empty(), "a corpse is not an attacker");
    }
}

#[cfg(test)]
mod death_edge_tests {
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use playerbot_world::{BotPosition, MockUnit, MockWorld};

    const KILLER: playerbot_world::UnitHandle = 500;

    /// The live death: a level-1 bot reclaimed its corpse with the Mangy Wolf that killed it still
    /// selected; the selection held the Combat FSM and the bot chased its killer to a second death.
    /// The death edge drops the target. upstream: `PlayerbotAI::OnDeath`.
    #[test]
    fn dying_drops_the_target() {
        let mut world = MockWorld::default();
        world.with_state(|s| {
            s.world_snap.self_ = MockUnit {
                is_alive: true,
                level: 1,
                health: 50,
                max_health: 50,
                current_target: KILLER,
                pos: BotPosition::default(),
                ..MockUnit::default()
            };
            s.world_snap.server_time_ms = 10_000;
            s.units.insert(
                KILLER,
                MockUnit {
                    is_alive: true,
                    level: 5,
                    health: 100,
                    max_health: 100,
                    ..MockUnit::default()
                },
            );
            s.attackable.insert(KILLER);
        });
        let mut bot =
            crate::bot::init::create_bot(1, world, PlayerClass::Mage, PlayerSpec::MageFrost);
        bot.interface.tick(100);
        super::tick(&mut bot, 100, false);

        bot.interface.with_state(|s| {
            s.world_snap.self_.is_alive = false;
            s.world_snap.self_.health = 0;
        });
        bot.interface.tick(100);
        super::tick(&mut bot, 100, false);
        assert_eq!(bot.self_current_target(), 0, "a dead bot has no target");
        assert_eq!(bot.settings.focus_target, None);
    }
}

#[cfg(test)]
mod death_count_tests {
    use super::{death_count_after_death, death_count_after_progress};

    #[test]
    fn a_solo_death_bumps_the_count() {
        // Arrange / Act
        let after = death_count_after_death(1, false, false);

        // Assert
        assert_eq!(after, 2);
    }

    #[test]
    fn a_battleground_or_mastered_death_does_not_count() {
        // In a battleground, or while serving a human master, deaths are free.
        assert_eq!(death_count_after_death(2, true, false), 2);
        assert_eq!(death_count_after_death(2, false, true), 2);
    }

    #[test]
    fn any_xp_change_resets_the_count() {
        // A gain (1000 -> 1200) and a level-up wrap (1200 -> 50) both reset.
        assert_eq!(death_count_after_progress(3, Some(1000), 1200, None, 0), 0);
        assert_eq!(death_count_after_progress(3, Some(1200), 50, None, 0), 0);
    }

    #[test]
    fn the_first_observation_only_seeds() {
        // No previous XP / kills recorded yet -> the count is untouched.
        assert_eq!(death_count_after_progress(3, None, 1200, None, 5), 3);
    }

    #[test]
    fn each_honorable_kill_drops_the_count_by_one() {
        // Two new kills since last tick -> -2 (saturating at 0).
        assert_eq!(death_count_after_progress(3, Some(50), 50, Some(4), 6), 1);
        assert_eq!(death_count_after_progress(1, Some(50), 50, Some(4), 8), 0);
    }
}

#[cfg(test)]
mod gear_swap_tests {
    use super::gear_swap_for_combat_edge;
    use crate::bot::events::GearSet;
    use playerbot_world::BotRole;

    #[test]
    fn an_assigned_tank_swaps_to_its_tank_set_on_engage_and_dps_on_disengage() {
        assert_eq!(
            gear_swap_for_combat_edge(Some(BotRole::TANK), true),
            Some(GearSet::Tank)
        );
        assert_eq!(
            gear_swap_for_combat_edge(Some(BotRole::TANK), false),
            Some(GearSet::Dps)
        );
    }

    #[test]
    fn non_tank_slots_and_the_unassigned_never_swap() {
        // A pure DPS / healer carries one kit; a solo bot has no coordinator assignment. Neither has
        // a second set, so a combat edge produces no swap in either direction.
        for role in [
            None,
            Some(BotRole::DPS),
            Some(BotRole::HEAL),
            Some(BotRole::NONE),
        ] {
            assert_eq!(gear_swap_for_combat_edge(role, true), None);
            assert_eq!(gear_swap_for_combat_edge(role, false), None);
        }
    }
}

#[cfg(test)]
mod slot_narration_tests {
    use super::slot_narration;
    use playerbot_world::RaidSlot;

    #[test]
    fn each_slot_speaks_a_distinct_line() {
        // The observable of raid-order binding: two tanks call *different* assignments, so the master
        // never hears two bots both claim "tank". OT1 ≠ OT2 keeps a whole off-tank line unambiguous.
        let mt = slot_narration(RaidSlot::MainTank);
        let ot1 = slot_narration(RaidSlot::OffTank(1));
        let ot2 = slot_narration(RaidSlot::OffTank(2));
        assert!(mt.contains("Main tank"));
        assert!(ot1.contains("Off-tank 1"));
        assert!(ot2.contains("Off-tank 2"));
        assert_ne!(mt, ot1);
        assert_ne!(ot1, ot2);
        // Healer / DPS ordinals surface too, so coordinated heal/dps assignments read distinctly.
        assert!(slot_narration(RaidSlot::Healer(2)).contains("healer 2"));
        assert!(slot_narration(RaidSlot::Dps(3)).contains("slot 3"));
    }
}

#[cfg(test)]
mod movement_tests;

#[cfg(test)]
mod kit_tests;

#[cfg(test)]
mod healer_solo_tests;

#[cfg(test)]
mod self_defence_tests;

#[cfg(test)]
mod coordination_tests;

#[cfg(test)]
mod pull_tests;

#[cfg(test)]
mod lead_tests;

#[cfg(test)]
#[cfg(feature = "bot-debug")]
mod trace_tests;

#[cfg(test)]
#[cfg(not(feature = "bot-debug"))]
mod no_debug_tests;

/// A `pull` order is over once its pull is: the bot fights on by its own targeting, as after any
/// pull — a tank's `tank assist` free to take an add off the healer — instead of the order pinning
/// it to the pulled mob until that dies. An `attack` order (and the coordinator's body pull, an
/// attack) still owns the target to the end. upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/actions/PullActions.cpp `PullEndAction::Execute`
/// → `PullStrategy::OnPullEnded` (`SetTarget(nullptr)`: the pull target is cleared and the
/// strategy's `PullMultiplier` stops gating the other actions).
fn retire_ended_pull_order<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::bdi::desires::DesireKind;
    use crate::bdi::intentions::ForcedIntention;
    if bot.blackboard.pull.is_none()
        && matches!(
            bot.bdi.forced_intention,
            Some(ForcedIntention::Desire {
                desire: DesireKind::PullMobs,
                ..
            })
        )
    {
        bot.bdi.forced_intention = None;
        bot.bdi.intention_changed = true;
    }
}

/// How long a `get` may take before the bot gives up. upstream: `FetchObjectAction`'s 90-second
/// `fetch start time` check.
const FETCH_TIMEOUT_MS: u64 = 90_000;

/// End a `get` fetch whose outcome the `fetch` behaviour left on the blackboard, that ran out of
/// time, or whose strategy was turned off: clear the order, turn the strategy off, and tell the
/// requester when the object could not be had. The bot's mode was never changed, so it goes back to
/// what it was doing (a following bot comes back). upstream:
/// classic/src/modules/PlayerBots/playerbot/strategy/actions/LootAction.cpp
/// `FetchObjectAction::Execute` ("I could not get …, coming back.").
fn retire_ended_fetch<W: World + 'static>(bot: &mut BotState<W>) {
    use crate::bot::settings::{BotStateKind, StrategyFlags};
    use crate::engine::blackboard::{FETCH_FAILED, Key};
    let Some(order) = bot.settings.fetch.as_ref() else {
        return;
    };
    let outcome = bot.blackboard.get_u32(Key::FetchOutcome);
    let timed_out = bot.server_time_ms.saturating_sub(order.started_ms) > FETCH_TIMEOUT_MS;
    let switched_off = !bot
        .settings
        .strategies
        .get(BotStateKind::NonCombat)
        .contains(StrategyFlags::FETCH);
    if outcome.is_none() && !timed_out && !switched_off {
        return;
    }
    let (requester, name) = (order.requester, order.name.clone());
    bot.settings.fetch = None;
    bot.settings
        .strategies
        .get_mut(BotStateKind::NonCombat)
        .remove(StrategyFlags::FETCH);
    bot.blackboard.clear(Key::FetchOutcome);
    bot.blackboard.clear(Key::FetchTries);
    if !switched_off && requester != 0 && (timed_out || outcome == Some(FETCH_FAILED)) {
        bot.interface
            .whisper(requester, &format!("I could not get {name}, coming back."));
    }
}

#[cfg(test)]
mod rescue_tests;

#[cfg(test)]
mod broke_gear_tests {
    use super::movement_tests::bot;
    use super::recovery_tick;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::blackboard::Key;

    /// A bot that goes broke with broken gear marks the spot for the struggle hearth (home to its
    /// inn) and steps down to easy mobs; one that can still pay for a repair does neither.
    #[test]
    fn going_broke_with_broken_gear_marks_the_spot_for_the_hearth() {
        let mut broke = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
        broke.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 0;
            s.world_snap.is_overworld = true;
        });
        recovery_tick(&mut broke);
        assert!(broke.blackboard.get_vec3(Key::StruggleStartPos).is_some());
        assert!(broke.blackboard.get_u32(Key::StruggleLevelDrop).is_some());

        let mut solvent = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
        solvent.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 100_000;
        });
        recovery_tick(&mut solvent);
        assert!(solvent.blackboard.get_vec3(Key::StruggleStartPos).is_none());

        // In a battleground the hearth would leave the match: no mark (Arathi Basin, Dec 6).
        let mut in_bg = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
        in_bg.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 0;
            s.in_battleground = true;
        });
        recovery_tick(&mut in_bg);
        assert!(in_bg.blackboard.get_vec3(Key::StruggleStartPos).is_none());
    }
}
