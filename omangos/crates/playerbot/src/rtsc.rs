//! RTSC (Real-Time Strategy Control) — `PlayerBots` parity for spell-based RTS commands.
//!
//! The master casts Aedm (spell id 30758) on the ground; the core forwards
//! the impact position into the bot via the `playerbot_rtsc_spell` FFI,
//! which pushes a [`BotCommand::RtscSpellPosition`](crate::commands::BotCommand)
//! onto the per-bot command queue. What the bot does with that position
//! depends on [`BotSettings::rtsc_pending_action`] plus the two reserved
//! slots (`"jump"` and `"jump point"`) inside
//! [`BotSettings::rtsc_waypoints`].
//!
//! Reference: `../mangos-classic/src/modules/PlayerBots/playerbot/strategy/actions/RtscAction.cpp`.
//!
//! This module owns the shared helpers used by the `commands` dispatcher
//! so that the spell-level behavior (learn/unlearn Aedm, save-here marker
//! summon, jump two-stage recording, file import/export) is not scattered
//! across the command match arms.

use core::fmt::Write as _;

use crate::bot::settings::{BotStateKind, RtscAction, StrategyFlags};
use crate::bot::state::BotState;
use playerbot_world::{SpellId, World};

/// `PlayerBots` `RTSC_MOVE_SPELL` — Aedm ("Awesome Energetic Do Move"). Trained on
/// `rtsc select` / `rtsc toggle`, removed on `rtsc reset`.
pub const RTSC_MOVE_SPELL: u32 = 30758;

/// Entry id of the temporary waypoint marker creature summoned by
/// `rtsc save here` and `rtsc show <name>`. `PlayerBots` `RtscAction.cpp:85`,
/// `:278`.
pub const MARKER_ENTRY: u32 = 15631;
/// Marker despawn lifetime (ms).
pub const MARKER_DESPAWN_MS: u32 = 2000;
/// Marker visual scale applied via `Creature::SetObjectScale`.
pub const MARKER_SCALE: f32 = 0.5;

/// Reserved waypoint names used by the two-stage jump recorder.
pub const JUMP_SLOT: &str = "jump";
pub const JUMP_POINT_SLOT: &str = "jump point";

/// How long a queued [`RtscAction`] stays valid before
/// [`on_spell_land`] discards it. `PlayerBots` implicitly assumes the master
/// casts Aedm within ~5 s of typing `rtsc <verb>`; we double that to
/// avoid penalising slow connections, but a stale pending action
/// would otherwise hijack the next unrelated Aedm cast — see Gap #14.
pub const RTSC_PENDING_TTL_MS: u64 = 10_000;

/// Queue a [`RtscAction`] for the next [`on_spell_land`] call,
/// stamping it with the current server time. The TTL is checked at
/// drain time so a queued action that never sees an Aedm cast does
/// not poison subsequent commands.
pub fn queue_pending<W: World + 'static>(bot: &mut BotState<W>, action: RtscAction) {
    let now = bot.server_time_ms;
    bot.settings.rtsc_pending_action = Some((action, now));
}

/// Outcome of a [`jump_command`] invocation. The caller routes user-
/// visible error strings via its own reply channel.
#[derive(Debug, PartialEq, Eq)]
pub enum JumpCommandResult {
    /// First stage queued — bot is waiting for the next Aedm cast to
    /// populate the `"jump"` slot.
    StageOneQueued,
    /// Stale state detected (`"jump"` populated but `"jump point"`
    /// missing, and the user typed `rtsc jump` again). Both slots
    /// cleared and the `rtsc jump` strategy bit stripped. Caller
    /// should surface `PlayerBots`' "Can't finish previous jump! Cancelling..."
    /// error (`RtscAction.cpp:330-332`).
    StaleCancelled,
    /// Both slots already populated — another jump is in progress.
    /// Caller should surface `PlayerBots`' "Another jump is in process!
    /// Use 'rtsc jump reset' to stop it" error (`RtscAction.cpp:336-338`).
    AlreadyInProgress,
}

/// Ensure Aedm is learned on the bot. No-op when already known.
/// Mirrors `PlayerBots` `RtscAction.cpp:23-28` — the implicit learn happens on
/// every `rtsc <verb>` invocation *except* `reset`, so callers for
/// `select` / `toggle` / `move` / `save` / `jump` / `go` / `show` /
/// `last` / `file` all go through this.
pub fn ensure_spell_learned<W: World + 'static>(bot: &mut BotState<W>) {
    if !bot.interface.knows_spell(SpellId(RTSC_MOVE_SPELL)) {
        bot.interface.bot_learn_spell(RTSC_MOVE_SPELL);
    }
}

/// `rtsc select` — enable RTSC control for this bot.
pub fn select<W: World + 'static>(bot: &mut BotState<W>) {
    ensure_spell_learned(bot);
    bot.settings.rtsc_selected = true;
    bot.settings.rtsc_pending_action = None;
}

/// `rtsc cancel` — disable RTSC control. Keeps saved waypoints.
pub fn cancel<W: World + 'static>(bot: &mut BotState<W>) {
    bot.settings.rtsc_selected = false;
    bot.settings.rtsc_pending_action = None;
}

/// `rtsc toggle` — flip the selected state; learn Aedm if re-enabling.
pub fn toggle<W: World + 'static>(bot: &mut BotState<W>) {
    if bot.settings.rtsc_selected {
        bot.settings.rtsc_selected = false;
        bot.settings.rtsc_pending_action = None;
    } else {
        ensure_spell_learned(bot);
        bot.settings.rtsc_selected = true;
    }
}

/// `rtsc reset` — unlearn Aedm and wipe every piece of RTSC state.
/// `PlayerBots` `RtscAction.cpp:29-44`: the reset path is the only `rtsc`
/// verb that skips the implicit learn — it fully clears state
/// including the saved-location blackboard entries.
pub fn reset<W: World + 'static>(bot: &mut BotState<W>) {
    bot.interface.bot_remove_spell(RTSC_MOVE_SPELL);
    bot.settings.rtsc_selected = false;
    bot.settings.rtsc_pending_action = None;
    bot.settings.rtsc_waypoints.clear();
    bot.settings.rtsc_last_seen = None;
    bot.settings
        .strategies
        .get_mut(BotStateKind::NonCombat)
        .remove(StrategyFlags::RTSC_JUMP);
}

/// `rtsc save here <name>` — record the bot's current position under
/// `name` and summon the 2-second marker creature so the master can
/// see what was saved. `PlayerBots` `RtscAction.cpp:78-88`.
pub fn save_here<W: World + 'static>(bot: &mut BotState<W>, name: String) {
    ensure_spell_learned(bot);
    let pos = bot.self_pos();
    bot.settings
        .rtsc_waypoints
        .insert(name, (pos.x, pos.y, pos.z));
    bot.interface.bot_summon_marker_creature(
        MARKER_ENTRY,
        pos.x,
        pos.y,
        pos.z,
        pos.o,
        MARKER_DESPAWN_MS,
        MARKER_SCALE,
    );
}

/// `rtsc show <name>` — summon the marker creature at a previously
/// saved waypoint (no-op if the waypoint doesn't exist). `PlayerBots`
/// `RtscAction.cpp:271-283`.
pub fn show_named<W: World + 'static>(bot: &mut BotState<W>, name: &str) -> bool {
    let Some(&(x, y, z)) = bot.settings.rtsc_waypoints.get(name) else {
        return false;
    };
    // Orientation isn't stored per-waypoint — PlayerBots uses the captured
    // `WorldPosition::getO()`. Until the waypoint storage tracks `o`,
    // we pass the bot's current orientation so the marker at least
    // faces something sensible.
    let o = bot.self_pos().o;
    bot.interface.bot_summon_marker_creature(
        MARKER_ENTRY,
        x,
        y,
        z,
        o,
        MARKER_DESPAWN_MS,
        MARKER_SCALE,
    );
    true
}

/// `rtsc last` — move to the last observed Aedm cast position, if any.
/// Returns `true` when a move was issued. `PlayerBots` `RtscAction.cpp:308-313`.
pub fn last<W: World + 'static>(bot: &mut BotState<W>) -> bool {
    if let Some((x, y, z)) = bot.settings.rtsc_last_seen {
        bot.interface.move_to(x, y, z);
        true
    } else {
        false
    }
}

/// `rtsc jump` — initiate or diagnose the two-stage jump recorder.
/// `PlayerBots` `RtscAction.cpp:315-344`.
///
/// - Stage one (no slots populated): queues [`RtscAction::Jump`] so
///   the next Aedm cast fills `"jump"`, and sets the `rtsc jump`
///   strategy bit on the `NonCombat` slot. Stage two is filled by the
///   spell-land consumer automatically — the user does *not* type
///   `rtsc jump` a second time.
/// - Stale state (`"jump"` populated but `"jump point"` missing):
///   wipes both slots, strips the strategy bit, returns
///   [`JumpCommandResult::StaleCancelled`].
/// - Both slots populated: returns
///   [`JumpCommandResult::AlreadyInProgress`] unchanged.
pub fn jump_command<W: World + 'static>(bot: &mut BotState<W>) -> JumpCommandResult {
    ensure_spell_learned(bot);
    let have_jump = bot.settings.rtsc_waypoints.contains_key(JUMP_SLOT);
    let have_point = bot.settings.rtsc_waypoints.contains_key(JUMP_POINT_SLOT);
    if !have_jump {
        queue_pending(bot, RtscAction::Jump);
        bot.settings
            .strategies
            .get_mut(BotStateKind::NonCombat)
            .insert(StrategyFlags::RTSC_JUMP);
        return JumpCommandResult::StageOneQueued;
    }
    if !have_point {
        // Stage one stored but nothing recorded stage two → stale. Wipe
        // and let the caller emit PlayerBots' cancel message.
        bot.settings.rtsc_waypoints.remove(JUMP_SLOT);
        bot.settings.rtsc_waypoints.remove(JUMP_POINT_SLOT);
        bot.settings.rtsc_pending_action = None;
        bot.settings
            .strategies
            .get_mut(BotStateKind::NonCombat)
            .remove(StrategyFlags::RTSC_JUMP);
        return JumpCommandResult::StaleCancelled;
    }
    JumpCommandResult::AlreadyInProgress
}

/// `rtsc jump reset` — always-safe cancel. `PlayerBots` `RtscAction.cpp:345-352`.
pub fn jump_reset<W: World + 'static>(bot: &mut BotState<W>) {
    bot.settings.rtsc_waypoints.remove(JUMP_SLOT);
    bot.settings.rtsc_waypoints.remove(JUMP_POINT_SLOT);
    bot.settings.rtsc_pending_action = None;
    bot.settings
        .strategies
        .get_mut(BotStateKind::NonCombat)
        .remove(StrategyFlags::RTSC_JUMP);
}

/// User-visible outcome of an [`on_spell_land`] call. The command
/// dispatcher uses this to whisper PlayerBots-style confirmations back to
/// the master ("Moved to X,Y,Z", "Saved as <name>", etc.). Variants
/// where no reply is appropriate (idle bot, stale pending) collapse
/// to [`SpellLandOutcome::Ignored`].
#[derive(Debug, Clone, PartialEq)]
pub enum SpellLandOutcome {
    /// `move`/`move exact` consumed — bot is heading to (x,y,z).
    Moved { x: f32, y: f32, z: f32, exact: bool },
    /// `save <name>` consumed — waypoint stored.
    Saved {
        name: String,
        x: f32,
        y: f32,
        z: f32,
    },
    /// First Aedm cast of a `jump` command — stage one stored.
    JumpStageOne { x: f32, y: f32, z: f32 },
    /// Second Aedm cast of a `jump` command — stage two stored,
    /// the executor leaf will now drive the jump rotation.
    JumpStageTwo { x: f32, y: f32, z: f32 },
    /// No pending action and the bot was selected — fell through to
    /// the default "follow the cast" move. No reply expected.
    DefaultMove { x: f32, y: f32, z: f32 },
    /// Either the bot was unselected with no pending action, or the
    /// pending action exceeded [`RTSC_PENDING_TTL_MS`] and was dropped.
    Ignored,
}

/// Consume an Aedm cast at `(x, y, z)`. Called from the
/// `BotCommand::RtscSpellPosition` handler. Updates `rtsc_last_seen`
/// unconditionally (`PlayerBots` `see spell location` AI value) then dispatches
/// on the pending action.
///
/// Returns a [`SpellLandOutcome`] so the command dispatcher can whisper
/// the appropriate user-visible confirmation. Pending actions queued
/// more than [`RTSC_PENDING_TTL_MS`] ago are silently discarded — see
/// Gap #14.
pub fn on_spell_land<W: World + 'static>(
    bot: &mut BotState<W>,
    x: f32,
    y: f32,
    z: f32,
) -> SpellLandOutcome {
    bot.settings.rtsc_last_seen = Some((x, y, z));

    let now = bot.server_time_ms;
    let pending = match bot.settings.rtsc_pending_action.take() {
        Some((action, queued_at)) if now.saturating_sub(queued_at) <= RTSC_PENDING_TTL_MS => {
            Some(action)
        }
        // Stale or absent — drop without dispatching to avoid hijacking
        // an unrelated Aedm cast. Caller falls through to the default
        // selected-move branch below.
        _ => None,
    };

    match pending {
        Some(RtscAction::Move { exact }) => {
            // Drive the move via the BDI forced-intention path so that
            // the next BT tick does not clobber it with follow / combat
            // movement. The intention router (see `bot::tick`) issues
            // `move_to` every tick until arrival, then clears the
            // intention. See Gap #10 / Gap #13.
            bot.bdi.forced_intention =
                Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc { x, y, z, exact });
            bot.bdi.intention_changed = true;
            SpellLandOutcome::Moved { x, y, z, exact }
        }
        Some(RtscAction::Save { name }) => {
            bot.settings.rtsc_waypoints.insert(name.clone(), (x, y, z));
            SpellLandOutcome::Saved { name, x, y, z }
        }
        Some(RtscAction::Jump) => {
            // Stage one or stage two, decided by which reserved slot
            // is still empty.
            if !bot.settings.rtsc_waypoints.contains_key(JUMP_SLOT) {
                bot.settings
                    .rtsc_waypoints
                    .insert(JUMP_SLOT.into(), (x, y, z));
                // Re-queue pending so the next Aedm cast fills the
                // stage-two slot without requiring the user to type
                // `rtsc jump` again.
                queue_pending(bot, RtscAction::Jump);
                SpellLandOutcome::JumpStageOne { x, y, z }
            } else if !bot.settings.rtsc_waypoints.contains_key(JUMP_POINT_SLOT) {
                bot.settings
                    .rtsc_waypoints
                    .insert(JUMP_POINT_SLOT.into(), (x, y, z));
                // Both slots populated — hand off to the forced-intention
                // jump executor (Gap #12).
                let Some(&stage1) = bot.settings.rtsc_waypoints.get(JUMP_SLOT) else {
                    return SpellLandOutcome::Ignored;
                };
                let stage2 = (x, y, z);
                bot.bdi.forced_intention =
                    Some(crate::bdi::intentions::ForcedIntention::JumpRtsc {
                        stage1,
                        stage2,
                        at_stage_two: false,
                    });
                bot.bdi.intention_changed = true;
                SpellLandOutcome::JumpStageTwo { x, y, z }
            } else {
                // Third cast while both slots are full: `jump reset`
                // required. No-op.
                SpellLandOutcome::Ignored
            }
        }
        None => {
            // No (live) pending action: fall through to a default move
            // when the bot is selected. PlayerBots doesn't do this explicitly —
            // it requires a queued command — but the Rust port has
            // historically fallen back to move-on-selected and some
            // callers rely on it. Keep the behavior but gated by
            // `rtsc_selected` so unselected bots don't chase master
            // casts intended for other bots.
            if bot.settings.rtsc_selected {
                bot.bdi.forced_intention =
                    Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc {
                        x,
                        y,
                        z,
                        exact: false,
                    });
                bot.bdi.intention_changed = true;
                SpellLandOutcome::DefaultMove { x, y, z }
            } else {
                SpellLandOutcome::Ignored
            }
        }
    }
}

/// Serialize matching waypoints into `PlayerBots`' CSV wire format
/// (`BOTNAME,name,x,y,z,o,map`). `name_glob == "*"` matches every
/// waypoint; otherwise a case-insensitive substring match applies.
/// Reserved jump slots are excluded from export — `PlayerBots` does not
/// distinguish them but re-importing stale jump state is always
/// wrong. The leading column is a fixed `"BOTNAME"` sentinel: the
/// importer ([`deserialize_waypoints`]) discards it, so the per-bot
/// identity plays no part in the round-trip. Returns the number of
/// rows written (for reply formatting) alongside the body string.
pub fn serialize_waypoints<W: World + 'static>(
    bot: &BotState<W>,
    name_glob: &str,
) -> (String, usize) {
    let map_id = bot.self_pos().map_id;
    let mut body = String::new();
    let mut count = 0usize;
    for (name, &(x, y, z)) in &bot.settings.rtsc_waypoints {
        if name == JUMP_SLOT || name == JUMP_POINT_SLOT {
            continue;
        }
        if !glob_matches(name_glob, name) {
            continue;
        }
        writeln!(body, "BOTNAME,{name},{x:.2},{y:.2},{z:.2},0.00,{map_id}")
            .expect("writing to a String is infallible");
        count += 1;
    }
    (body, count)
}

/// Parse a CSV body produced by [`serialize_waypoints`] and insert
/// matching rows into the bot's waypoints. Returns the number of
/// entries imported. `name_glob == "*"` matches all; otherwise
/// case-insensitive substring match. Malformed lines are silently
/// skipped (`PlayerBots` behavior — `RtscAction.cpp:236-262` uses `continue`
/// on parse failure without surfacing a user error).
pub fn deserialize_waypoints<W: World + 'static>(
    bot: &mut BotState<W>,
    body: &str,
    name_glob: &str,
) -> usize {
    let mut count = 0usize;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // `bot_name,location,x,y,z,o,map` — PlayerBots only requires 3 tokens
        // historically (bot, name, combined-position) but the Rust
        // writer always emits 7 columns, so we accept either layout.
        let mut tokens = line.split(',');
        // Skip bot-name column (always `"BOTNAME"` placeholder for now).
        let Some(_bot) = tokens.next() else { continue };
        let Some(name) = tokens.next() else { continue };
        let Some(x) = tokens.next().and_then(|s| s.trim().parse::<f32>().ok()) else {
            continue;
        };
        let Some(y) = tokens.next().and_then(|s| s.trim().parse::<f32>().ok()) else {
            continue;
        };
        let Some(z) = tokens.next().and_then(|s| s.trim().parse::<f32>().ok()) else {
            continue;
        };
        if !glob_matches(name_glob, name) {
            continue;
        }
        bot.settings
            .rtsc_waypoints
            .insert(name.to_string(), (x, y, z));
        count += 1;
    }
    count
}

/// `PlayerBots` glob matching for `rtsc file` args: `"*"` matches everything,
/// any other glob is a case-insensitive substring test. Reference:
/// `RtscAction.cpp:168` and `:254` — `PlayerBots` uses `std::string::find`
/// which is case-sensitive, but the Rust `parser::parse()`
/// lowercases command input (commands/parser.rs:221), so every glob
/// arriving here is already lowercase. We lowercase the candidate
/// too, so stored mixed-case names (e.g. user typed `rtsc save here
/// TankSpot`) still match `rtsc file save mc tankspot`.
fn glob_matches(glob: &str, candidate: &str) -> bool {
    if glob == "*" || glob.is_empty() {
        return true;
    }
    candidate.to_ascii_lowercase().contains(glob)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::bot::settings::RtscAction;
    use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
    use playerbot_world::BotRole;
    use playerbot_world::SpellId;
    use playerbot_world::World;
    use playerbot_world::{BotPosition, MockUnit, MockWorld};

    fn fake_bot() -> BotState<MockWorld> {
        fake_bot_with(MockWorld::default())
    }

    fn fake_bot_with(iface: MockWorld) -> BotState<MockWorld> {
        use crate::bot::state::BotTrees;
        use crate::engine::bt::Bt;
        BotState::new(
            1,
            iface,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            BotTrees {
                combat: Bt::Noop,
                world: Bt::Noop,
                dead: Bt::Noop,
                maintenance: Bt::Noop,
            },
        )
    }

    #[test]
    fn select_learns_aedm_once() {
        let mut bot = fake_bot();
        select(&mut bot);
        assert!(bot.settings.rtsc_selected);
        // Idempotent — second select doesn't re-learn.
        select(&mut bot);
        // Access the fake via snapshot (downcast is painful with `Box<dyn>`
        // — instead observe via `knows_spell` round-trip).
        assert!(bot.interface.knows_spell(SpellId(RTSC_MOVE_SPELL)));
    }

    #[test]
    fn reset_unlearns_and_wipes() {
        let mut bot = fake_bot();
        select(&mut bot);
        bot.settings
            .rtsc_waypoints
            .insert("tank".into(), (1.0, 2.0, 3.0));
        bot.settings.rtsc_last_seen = Some((4.0, 5.0, 6.0));
        bot.settings
            .strategies
            .get_mut(BotStateKind::NonCombat)
            .insert(StrategyFlags::RTSC_JUMP);

        reset(&mut bot);
        assert!(!bot.settings.rtsc_selected);
        assert!(bot.settings.rtsc_waypoints.is_empty());
        assert!(bot.settings.rtsc_last_seen.is_none());
        assert!(
            !bot.settings
                .strategies
                .get(BotStateKind::NonCombat)
                .contains(StrategyFlags::RTSC_JUMP)
        );
        assert!(!bot.interface.knows_spell(SpellId(RTSC_MOVE_SPELL)));
    }

    #[test]
    fn on_spell_land_updates_last_seen_and_moves_when_pending_move() {
        let mut bot = fake_bot();
        queue_pending(&mut bot, RtscAction::Move { exact: false });
        let outcome = on_spell_land(&mut bot, 100.0, 200.0, 50.0);
        assert_eq!(bot.settings.rtsc_last_seen, Some((100.0, 200.0, 50.0)));
        assert!(bot.settings.rtsc_pending_action.is_none());
        assert!(matches!(
            outcome,
            SpellLandOutcome::Moved { exact: false, .. }
        ));
        // Forced intention should now drive the move.
        assert!(matches!(
            bot.bdi.forced_intention,
            Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc { .. })
        ));
    }

    #[test]
    fn on_spell_land_records_save_under_name() {
        let mut bot = fake_bot();
        queue_pending(
            &mut bot,
            RtscAction::Save {
                name: "tank spot".into(),
            },
        );
        let outcome = on_spell_land(&mut bot, 10.0, 20.0, 30.0);
        assert_eq!(
            bot.settings.rtsc_waypoints.get("tank spot"),
            Some(&(10.0, 20.0, 30.0))
        );
        assert!(matches!(outcome, SpellLandOutcome::Saved { .. }));
    }

    #[test]
    fn on_spell_land_drops_stale_pending() {
        let mut bot = fake_bot();
        // Queue at t=0, then advance the snapshot clock past the TTL.
        queue_pending(&mut bot, RtscAction::Move { exact: false });
        bot.server_time_ms = RTSC_PENDING_TTL_MS + 1;
        let outcome = on_spell_land(&mut bot, 1.0, 2.0, 3.0);
        // Pending was discarded; bot was not selected, so we ignore.
        assert!(matches!(outcome, SpellLandOutcome::Ignored));
        assert!(bot.bdi.forced_intention.is_none());
    }

    #[test]
    fn jump_two_stage_records_both_slots() {
        let mut bot = fake_bot();
        assert_eq!(jump_command(&mut bot), JumpCommandResult::StageOneQueued);
        assert!(
            bot.settings
                .strategies
                .get(BotStateKind::NonCombat)
                .contains(StrategyFlags::RTSC_JUMP)
        );
        // First Aedm cast → "jump" slot populated, pending re-armed.
        let outcome = on_spell_land(&mut bot, 1.0, 2.0, 3.0);
        assert_eq!(
            bot.settings.rtsc_waypoints.get(JUMP_SLOT),
            Some(&(1.0, 2.0, 3.0))
        );
        assert!(matches!(outcome, SpellLandOutcome::JumpStageOne { .. }));
        assert!(matches!(
            bot.settings.rtsc_pending_action,
            Some((RtscAction::Jump, _))
        ));
        // Second Aedm cast → "jump point" slot populated, pending cleared,
        // forced intention queued.
        let outcome = on_spell_land(&mut bot, 4.0, 5.0, 6.0);
        assert_eq!(
            bot.settings.rtsc_waypoints.get(JUMP_POINT_SLOT),
            Some(&(4.0, 5.0, 6.0))
        );
        assert!(bot.settings.rtsc_pending_action.is_none());
        assert!(matches!(outcome, SpellLandOutcome::JumpStageTwo { .. }));
        assert!(matches!(
            bot.bdi.forced_intention,
            Some(crate::bdi::intentions::ForcedIntention::JumpRtsc { .. })
        ));
    }

    #[test]
    fn jump_command_detects_stale_and_cancels() {
        let mut bot = fake_bot();
        // Simulate stale state: jump slot set, jump point missing,
        // and the user types `rtsc jump` again.
        bot.settings
            .rtsc_waypoints
            .insert(JUMP_SLOT.into(), (1.0, 2.0, 3.0));
        bot.settings
            .strategies
            .get_mut(BotStateKind::NonCombat)
            .insert(StrategyFlags::RTSC_JUMP);
        assert_eq!(jump_command(&mut bot), JumpCommandResult::StaleCancelled);
        assert!(!bot.settings.rtsc_waypoints.contains_key(JUMP_SLOT));
        assert!(
            !bot.settings
                .strategies
                .get(BotStateKind::NonCombat)
                .contains(StrategyFlags::RTSC_JUMP)
        );
    }

    #[test]
    fn jump_command_reports_in_progress_when_both_slots_full() {
        let mut bot = fake_bot();
        bot.settings
            .rtsc_waypoints
            .insert(JUMP_SLOT.into(), (1.0, 2.0, 3.0));
        bot.settings
            .rtsc_waypoints
            .insert(JUMP_POINT_SLOT.into(), (4.0, 5.0, 6.0));
        assert_eq!(jump_command(&mut bot), JumpCommandResult::AlreadyInProgress);
    }

    #[test]
    fn last_moves_to_recorded_cast() {
        let mut bot = fake_bot();
        assert!(!last(&mut bot));
        bot.settings.rtsc_last_seen = Some((7.0, 8.0, 9.0));
        assert!(last(&mut bot));
    }

    #[test]
    fn serialize_deserialize_round_trip_with_glob() {
        let mut bot = fake_bot();
        bot.settings
            .rtsc_waypoints
            .insert("tankspot".into(), (1.0, 2.0, 3.0));
        bot.settings
            .rtsc_waypoints
            .insert("healspot".into(), (4.0, 5.0, 6.0));
        // Jump slots must be excluded from the export even with "*".
        bot.settings
            .rtsc_waypoints
            .insert(JUMP_SLOT.into(), (9.0, 9.0, 9.0));

        let (body, n) = serialize_waypoints(&bot, "*");
        assert_eq!(n, 2);
        assert!(!body.contains(",jump,"));

        // Clear and reimport.
        bot.settings.rtsc_waypoints.clear();
        let imported = deserialize_waypoints(&mut bot, &body, "*");
        assert_eq!(imported, 2);
        assert_eq!(
            bot.settings.rtsc_waypoints.get("tankspot"),
            Some(&(1.0, 2.0, 3.0))
        );
    }

    #[test]
    fn serialize_respects_name_glob() {
        let mut bot = fake_bot();
        bot.settings
            .rtsc_waypoints
            .insert("magmadar range".into(), (1.0, 2.0, 3.0));
        bot.settings
            .rtsc_waypoints
            .insert("lucifron tank".into(), (4.0, 5.0, 6.0));
        let (body, n) = serialize_waypoints(&bot, "magmadar");
        assert_eq!(n, 1);
        assert!(body.contains("magmadar range"));
        assert!(!body.contains("lucifron"));
    }

    #[test]
    fn save_here_summons_marker_and_stores_waypoint() {
        let mut world = MockWorld::default();
        world.set_self(MockUnit {
            pos: BotPosition {
                x: 10.0,
                y: 20.0,
                z: 30.0,
                o: 0.0,
                map_id: 0,
            },
            ..Default::default()
        });
        let mut bot = fake_bot_with(world);
        save_here(&mut bot, "spawn".into());
        assert_eq!(
            bot.settings.rtsc_waypoints.get("spawn"),
            Some(&(10.0, 20.0, 30.0))
        );
        // Aedm was auto-learned as a side effect.
        assert!(bot.interface.knows_spell(SpellId(RTSC_MOVE_SPELL)));
    }

    #[test]
    fn file_round_trip_via_interface() {
        let mut bot = fake_bot();
        bot.settings
            .rtsc_waypoints
            .insert("tankspot".into(), (1.0, 2.0, 3.0));
        let (body, n) = serialize_waypoints(&bot, "*");
        assert_eq!(n, 1);
        assert!(bot.interface.bot_write_log_file("raid.csv", &body));

        bot.settings.rtsc_waypoints.clear();
        let loaded = bot
            .interface
            .bot_read_log_file("raid.csv")
            .expect("raid.csv was written");
        let imported = deserialize_waypoints(&mut bot, &loaded, "*");
        assert_eq!(imported, 1);
        assert!(bot.settings.rtsc_waypoints.contains_key("tankspot"));
    }
}
