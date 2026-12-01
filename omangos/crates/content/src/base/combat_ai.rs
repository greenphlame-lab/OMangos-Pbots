//! `CombatAI`'s on-kill reactions: a random slay line or sound when the creature kills a player,
//! at most once every ten seconds.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/base/CombatAI.cpp` (`CombatAI::AddOnKillText`,
//! `CombatAI::AddOnKillSound`, `CombatAI::KilledUnit`).

use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::world::ScriptCtx;

/// How long after one reaction the next kill stays silent. upstream: `KilledUnit`'s
/// `ResetTimer(ACTION_ON_KILL_COOLDOWN, 10000)`.
pub const ON_KILL_COOLDOWN_MS: u32 = 10_000;

/// One entry of a creature's on-kill pool. upstream: the `m_onDeathReactions` pair
/// (`second == true` is a sound).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReaction {
    /// A `broadcast_text` line, said at the victim. upstream: `AddOnKillText`.
    Text(u32),
    /// A legacy `script_texts` line (a negative entry), said at the victim. Upstream hands these to
    /// `AddOnKillText` too, where `DoBroadcastText` refuses every entry `<= 0` and the creature
    /// says nothing; see `UPSTREAM_BUGS.md` (Onyxia never taunts a slain raider).
    ScriptText(i32),
    /// A sound played to everyone nearby. upstream: `AddOnKillSound`.
    Sound(u32),
}

/// The cooldown of a creature's on-kill reactions; the pool itself is the script's own `const`
/// slice, handed to [`killed_unit`](Self::killed_unit). upstream: `CombatAI::m_onKillCooldown` and
/// the `ACTION_ON_KILL_COOLDOWN` custom action (a `TIMER_ALWAYS` timer, so it runs out of combat
/// too). `CombatAI::Reset` also clears it; a script whose `Reset` chains there sets this back to
/// its default.
#[derive(Clone, Copy, Debug, Default)]
pub struct OnKillReactions {
    /// Time left until the next kill may react; `None` when it may now.
    cooldown_ms: Option<u32>,
}

impl OnKillReactions {
    /// Advances the cooldown. Call every AI tick, in or out of combat. upstream: the
    /// `ACTION_ON_KILL_COOLDOWN` timer (`m_onKillCooldown = false` when it fires).
    pub fn update(&mut self, diff: u32) {
        if let Some(remaining) = self.cooldown_ms {
            self.cooldown_ms = remaining.checked_sub(diff).filter(|&left| left > 0);
        }
    }

    /// The creature killed `victim`: a living creature that killed a player, off cooldown, plays one
    /// of `reactions` at random and starts the ten-second cooldown. upstream: `CombatAI::KilledUnit`.
    pub fn killed_unit(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        victim: ObjectGuid,
        reactions: &[KillReaction],
    ) {
        let me = ctx.me();
        if !ctx.unit_alive(me) || !victim.is_player() {
            return;
        }
        if self.cooldown_ms.is_some() {
            return;
        }
        let Some(&reaction) = reactions.choose(&mut rand::rng()) else {
            return;
        };
        self.cooldown_ms = Some(ON_KILL_COOLDOWN_MS);
        match reaction {
            KillReaction::Sound(sound) => ctx.play_direct_sound(sound),
            KillReaction::Text(text) => ctx.broadcast_text(text, Some(victim)),
            KillReaction::ScriptText(text) => ctx.script_text(text, Some(victim)),
        }
    }
}

/// Pins `CombatAI::KilledUnit`'s contract on a scripted `boss`: its first player kill draws
/// exactly one reaction heard by `player`, a second inside the ten-second cooldown draws none,
/// killing the non-player `creature` draws none, once the cooldown is out a player kill reacts
/// again, and a dead boss never reacts. The caller loads the boss's slay lines into the harness.
/// Leaves the boss at zero health.
#[cfg(test)]
pub(crate) fn assert_reacts_to_player_kills_once_per_ten_seconds(
    map: &mut world_core::world::testkit::ScriptHarness,
    boss: ObjectGuid,
    player: ObjectGuid,
    creature: ObjectGuid,
    name: &str,
) {
    /// `SMSG_MESSAGECHAT` / `SMSG_PLAY_SOUND`.
    const SMSG_MESSAGECHAT: u16 = 0x0096;
    const SMSG_PLAY_SOUND: u16 = 0x02D2;
    let reactions = |map: &mut world_core::world::testkit::ScriptHarness| {
        map.sent_opcodes(player)
            .into_iter()
            .filter(|&op| op == SMSG_MESSAGECHAT || op == SMSG_PLAY_SOUND)
            .count()
    };
    let _ = reactions(map);

    map.dispatch(boss, |script, ctx| script.killed_unit(ctx, player));
    assert_eq!(
        reactions(map),
        1,
        "{name}: the first player kill reacts once"
    );

    map.update(boss, ON_KILL_COOLDOWN_MS - 1);
    let _ = reactions(map);
    map.dispatch(boss, |script, ctx| script.killed_unit(ctx, player));
    assert_eq!(reactions(map), 0, "{name}: silent inside the cooldown");

    map.update(boss, 1);
    let _ = reactions(map);
    map.dispatch(boss, |script, ctx| script.killed_unit(ctx, creature));
    assert_eq!(reactions(map), 0, "{name}: a creature kill never reacts");

    map.dispatch(boss, |script, ctx| script.killed_unit(ctx, player));
    assert_eq!(
        reactions(map),
        1,
        "{name}: reacts again once the cooldown is out"
    );

    map.update(boss, ON_KILL_COOLDOWN_MS);
    let _ = reactions(map);
    if let Some(body) = map.creature_mut(boss) {
        body.health = 0;
    }
    map.dispatch(boss, |script, ctx| script.killed_unit(ctx, player));
    assert_eq!(reactions(map), 0, "{name}: a dead killer never reacts");
}
