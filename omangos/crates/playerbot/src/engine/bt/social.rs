//! Social / chat behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! Chat-bark leaves: contextual `/say` barks (low health/mana, big pull) and telling a target to the
//! group. Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::ok;

/// upstream `AiPlayerbot.CriticalHealth` (default 20%). Hardcoded like the other BT thresholds
/// (e.g. `MANA_DRINK_THRESHOLD`) until `BotAiConfig` is plumbed through `TickContext`.
const SAY_CRITICAL_HEALTH: f32 = 0.20;
/// upstream `AiPlayerbot.LowHealth` (default 50%).
const SAY_LOW_HEALTH: f32 = 0.50;
/// upstream `AiPlayerbot.LowMana` (default 15%).
const SAY_LOW_MANA: f32 = 0.15;
/// upstream `RangedMediumAoeTrigger = AoeTrigger(ai, 3)` — fires at this many attackers.
const SAY_MEDIUM_AOE: usize = 3;

/// Say a combat bark when its trigger condition holds (upstream `SayStrategy` → `SayAction`). The
/// `say` strategy gate and the 30s `last said` throttle live in the wiring
/// (the `say_bark` behaviour, `behaviours/combat_reactions/say_bark.rs`); this leaf evaluates the trigger and speaks.
/// Returns Failure when the condition is inactive so a wrapping `Throttle` does not arm.
pub(crate) fn tick_say_bark<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    bark: crate::say::SayBark,
) -> BtResult {
    use crate::say::SayBark;
    if super::is_self_bot(ctx) || !ctx.interface.bot_human_player_nearby(60.0) {
        return BtResult::Failure;
    }
    let hp = ctx.self_hp_pct();
    let active = match bark {
        // health% < CriticalHealth (`CriticalHealthTrigger`).
        SayBark::CriticalHealth => hp < SAY_CRITICAL_HEALTH,
        // CriticalHealth ≤ health% < LowHealth (`LowHealthTrigger`'s [min, max) range).
        SayBark::LowHealth => (SAY_CRITICAL_HEALTH..SAY_LOW_HEALTH).contains(&hp),
        // `has mana` and mana% < LowMana (`LowManaTrigger`). `self_power_type() == 0` is POWER_MANA;
        // `SelfManaPct` cannot be used here because it reports 0 for non-mana users.
        SayBark::LowMana => ctx.self_power_type() == 0 && ctx.self_mana_pct() < SAY_LOW_MANA,
        // ≥ 3 attackers in the fight (`AoeTrigger`).
        SayBark::Aoe => ctx.attackers.len() >= SAY_MEDIUM_AOE,
    };
    if !active {
        return BtResult::Failure;
    }
    // upstream `SayAction::Execute`'s placeholders: the tank's (else the bot's) target, the bot's
    // side, and the subzone it stands in.
    let target_name = ctx
        .current_target()
        .map(|t| ctx.interface.unit_name(t))
        .unwrap_or_default();
    let faction = if crate::login::population::team_of_race(ctx.interface.unit_race(ctx.bot_handle))
        == playerbot_world::zone_team::TEAM_ALLIANCE
    {
        "Alliance"
    } else {
        "Horde"
    };
    let (_, subzone) = ctx.interface.bot_zone_and_area_names();
    let mut rng = crate::town_life::Draws::new(ctx.server_time_ms, ctx.bot_handle, 0x5A7);
    let placeholders = [
        ("<target>", target_name.as_str()),
        ("<randomfaction>", faction),
        ("<subzone>", subzone.as_str()),
    ];
    let Some((line, yell)) =
        crate::say::bark_line(bark.key(), &placeholders, rng.next(), rng.next())
    else {
        return BtResult::Failure;
    };
    if yell {
        ok(ctx.interface.yell(&line))
    } else {
        ok(ctx.interface.say(&line, 0))
    }
}

/// Greet a human walking past: face them and `/hello` at them (upstream `GreetAction::Execute`),
/// and now and then (`[playerbots.town_life].greet_say_chance_pct`) say a `hello` line from the
/// text catalog too. Who counts as new — a real human in range the bot has not greeted while they
/// stayed — is the world's call. Failure when nobody new is near, so the wrapping throttle does not
/// arm.
pub(crate) fn tick_greet_nearby_player<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    if super::is_self_bot(ctx) {
        return BtResult::Failure;
    }
    let cfg = &crate::config::get().town_life;
    let mut rng = crate::town_life::Draws::new(ctx.server_time_ms, ctx.bot_handle, 0x6E37);
    let line = if rng.chance(cfg.greet_say_chance_pct) {
        crate::text_mgr::get()
            .bot_text("hello", rng.next())
            .map(|entry| entry.text_for(cfg.text_locale).to_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    ok(ctx.interface.bot_greet_nearby_player(&line))
}

/// Whisper the master `"Attacking <target>"` on a target change (upstream `TellTargetStrategy` →
/// `TellTargetAction`, fired by the `target changed` combat trigger). The requester is the bot's
/// master (`event.getOwner() ? owner : GetMaster()`; the auto-trigger has no owner), so an
/// autonomous bot with no master reports to nobody — faithfully inert. `TellTargetReported` mirrors
/// upstream's `"old target"` value so the report fires only on an actual change.
pub(crate) fn tick_tell_target<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    if super::is_self_bot(ctx) {
        return BtResult::Failure;
    }
    let Some(master) = ctx.master_guid else {
        return BtResult::Failure;
    };
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    // Fire only when the target differs from the last one reported (upstream's "old target").
    if ctx.blackboard.get_handle(Key::TellTargetReported) == Some(target) {
        return BtResult::Failure;
    }
    let name = ctx.interface.unit_name(target);
    ctx.blackboard
        .set(Key::TellTargetReported, Value::Handle(target));
    ok(ctx
        .interface
        .tell_player(master, &format!("Attacking {name}")))
}
