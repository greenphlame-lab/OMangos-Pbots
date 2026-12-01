//! Per-player memory of the unsolicited guild offers bots have already pushed at them.
//!
//! A guilded officer bot recruits (`Bt::GuildInviteNearby`) and a charter-holding bot collects
//! signatures (`Bt::PetitionOfferNearby`) on their own ~10s behaviour-tree throttles, and the
//! candidate scans knew nothing about who had already been asked. The guild registry's pending-
//! invite gate only holds while the dialog is open, so the tick after a player clicked Decline the
//! invite came straight back — and every other officer bot in sight was running its own timer at
//! the same person. This module is the ledger that makes a refusal mean something.
//!
//! The policy is a pure type: every method takes the clock and the config explicitly, so it carries
//! no map state and tests against a synthetic clock.
//!
//! upstream: no counterpart. Playerbots gates only on `Player::GetGuildIdInvited` (a *pending*
//! invite) and records nothing on a decline; see `docs/porting/UPSTREAM_BUGS.md` (U42).

use std::collections::HashMap;

use shared::ObjectGuid;

use crate::config::BotSocial;

/// Entry count above which a write also sweeps expired entries. Well above any plausible number of
/// players being recruited at once, so the sweep is off the hot path in normal play and only exists
/// to stop a long-uptime map from accumulating dead entries. Not a config knob — an operator has no
/// reason to reason about it.
const SOLICIT_SWEEP_THRESHOLD: usize = 4096;

/// Which unsolicited offer a bot is about to push at a player: an invite into a guild, or a request
/// to sign a specific guild charter. The two share one memory because the player sees one stream of
/// popups, not two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SolicitSource {
    /// A guild invite (`SMSG_GUILD_INVITE`), keyed by the inviting guild's id.
    Guild(u32),
    /// A charter-signature offer (`SMSG_OFFER_PETITION`), keyed by the charter's petition id.
    Petition(u32),
}

/// What one solicited player is owed: when anyone may ask again, when each individual guild or
/// charter may ask again, and how many times in a row they have said no.
#[derive(Debug, Default)]
struct SolicitState {
    /// No bot may solicit this player at all before this (map-clock ms).
    quiet_until_ms: u64,
    /// Per-source deadlines (map-clock ms). A declined source sits here for the long window.
    sources: HashMap<SolicitSource, u64>,
    /// Consecutive declines, so the global quiet window escalates. Saturates.
    declines: u32,
}

impl SolicitState {
    /// Whether any deadline in this entry is still in the future — i.e. whether it is still doing
    /// work and must survive a sweep.
    fn live(&self, now_ms: u64) -> bool {
        self.quiet_until_ms > now_ms || self.sources.values().any(|&until| until > now_ms)
    }
}

/// Per-player solicitation memory for one map. See [`BotMirror::solicits`](super::bot_mirror::BotMirror::solicits).
#[derive(Debug, Default)]
pub(crate) struct BotSolicitMemory {
    players: HashMap<ObjectGuid, SolicitState>,
}

/// `now_ms + secs`, saturating — so a huge configured window cannot wrap the clock.
fn deadline(now_ms: u64, secs: u64) -> u64 {
    now_ms.saturating_add(secs.saturating_mul(1_000))
}

impl BotSolicitMemory {
    /// Whether a bot may push `source`'s offer at `target` right now. Both tiers must be clear: the
    /// global quiet (any bot, any guild, any charter) and this specific source's own cooldown.
    ///
    /// Deliberately takes no config — the deadlines are already absolute — so the recruit scan pays
    /// two hash lookups and two integer compares per candidate.
    pub(crate) fn may_solicit(
        &self,
        target: ObjectGuid,
        source: SolicitSource,
        now_ms: u64,
    ) -> bool {
        let Some(state) = self.players.get(&target) else {
            return true;
        };
        state.quiet_until_ms <= now_ms
            && state
                .sources
                .get(&source)
                .is_none_or(|&until| until <= now_ms)
    }
    /// Records that `source` just asked `target`, whatever the answer turns out to be. Arms the
    /// short global quiet (so a crowd cannot stack popups) and the long per-source cooldown (so an
    /// *ignored* dialog is not re-offered by the same guild on the next tick).
    ///
    /// Deadlines only ever move forward, so recording the same send twice — the map-side gate and
    /// the world registry's own notification both fire for one bot invite — is idempotent.
    pub(crate) fn note_solicited(
        &mut self,
        target: ObjectGuid,
        source: SolicitSource,
        now_ms: u64,
        cfg: &BotSocial,
    ) {
        self.sweep_if_large(now_ms);
        let state = self.players.entry(target).or_default();
        state.quiet_until_ms = state
            .quiet_until_ms
            .max(deadline(now_ms, u64::from(cfg.solicit_quiet_secs)));
        let until = deadline(now_ms, u64::from(cfg.source_cooldown_secs));
        let slot = state.sources.entry(source).or_default();
        *slot = (*slot).max(until);
    }

    /// Records that `target` refused `source`. The refused source goes quiet for the long window,
    /// and every bot goes quiet for an escalating one — 15 minutes, then 30, then an hour, up to
    /// the configured cap — so a crowd of recruiters from different guilds converges on silence
    /// instead of each getting a free first ask.
    pub(crate) fn note_declined(
        &mut self,
        target: ObjectGuid,
        source: SolicitSource,
        now_ms: u64,
        cfg: &BotSocial,
    ) {
        self.sweep_if_large(now_ms);
        let state = self.players.entry(target).or_default();
        // Double per consecutive refusal, capped. A cap below the base would silently shorten the
        // first window, so the cap floors at the base rather than inverting the two. The shift is
        // clamped and done in `u64`: `decline_quiet_secs` is operator input, and `<<` on `u32` is a
        // panic in debug and a silent wrap in release.
        let cap = u64::from(cfg.decline_quiet_max_secs.max(cfg.decline_quiet_secs));
        let quiet_secs = (u64::from(cfg.decline_quiet_secs) << state.declines.min(24)).min(cap);
        state.declines = state.declines.saturating_add(1);
        state.quiet_until_ms = state.quiet_until_ms.max(deadline(now_ms, quiet_secs));
        let until = deadline(now_ms, u64::from(cfg.decline_source_cooldown_secs));
        let slot = state.sources.entry(source).or_default();
        *slot = (*slot).max(until);
    }

    /// Forgets `target` entirely. Called when they join a guild: they are no longer a recruit
    /// candidate, and if they later leave the guild they meet a world that has forgotten.
    #[cfg(feature = "playerbots")]
    pub(crate) fn forget(&mut self, target: ObjectGuid) {
        self.players.remove(&target);
    }

    /// Drops entries whose every deadline has passed, once the table has grown past
    /// [`SOLICIT_SWEEP_THRESHOLD`]. Amortised O(1) per write, and bounded by the longest configured
    /// window — no timer and no maintenance tick.
    fn sweep_if_large(&mut self, now_ms: u64) {
        if self.players.len() <= SOLICIT_SWEEP_THRESHOLD {
            return;
        }
        self.players.retain(|_, state| state.live(now_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minute in the map-clock's milliseconds.
    const MIN: u64 = 60 * 1_000;

    fn player(counter: u64) -> ObjectGuid {
        ObjectGuid::from_raw(counter)
    }

    /// The shipped defaults: 2 min global quiet, 15 min escalating decline quiet capped at 4 h,
    /// 30 min per-source cooldown, 24 h per-source after a refusal.
    fn cfg() -> BotSocial {
        BotSocial::default()
    }

    #[test]
    fn a_fresh_player_may_be_solicited() {
        let memory = BotSolicitMemory::default();
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(7), 0));
    }

    #[test]
    fn sending_an_invite_puts_that_guild_on_a_long_cooldown() {
        let mut memory = BotSolicitMemory::default();
        memory.note_solicited(player(1), SolicitSource::Guild(7), 0, &cfg());
        // The ignored-dialog case: the player never answered, and guild 7 must not ask again on the
        // next 10s tick. 30 minutes, not the 2-minute global window.
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(7), 29 * MIN));
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(7), 31 * MIN));
    }

    #[test]
    fn sending_an_invite_briefly_silences_every_other_guild() {
        let mut memory = BotSolicitMemory::default();
        memory.note_solicited(player(1), SolicitSource::Guild(7), 0, &cfg());
        // The anti-burst window: a crowd of recruiters cannot stack popups faster than the player
        // can dismiss them. Shorter than the per-source cooldown, so guild 8 is back after it.
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(8), MIN));
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(8), 3 * MIN));
    }

    #[test]
    fn a_decline_silences_the_declined_guild_for_the_session() {
        let mut memory = BotSolicitMemory::default();
        memory.note_solicited(player(1), SolicitSource::Guild(7), 0, &cfg());
        memory.note_declined(player(1), SolicitSource::Guild(7), MIN, &cfg());
        // Well past every global window, and past the plain sent-side cooldown: a guild you turned
        // down does not come back. This is the behaviour the registry's pending-invite gate could
        // never give, because a decline clears that gate.
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(7), 8 * 60 * MIN));
    }

    #[test]
    fn a_decline_does_not_silence_a_different_guild_forever() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        // Guild 8 is caught by the global quiet...
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(8), 10 * MIN));
        // ...but not by guild 7's refusal. Declining one guild is not opting out of the game.
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(8), 16 * MIN));
    }

    #[test]
    fn consecutive_declines_double_the_quiet_window() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        // First refusal: 15 minutes of quiet from every guild.
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(8), 16 * MIN));
        memory.note_declined(player(1), SolicitSource::Guild(8), 16 * MIN, &cfg());
        // Second: 30, not another 15 — so the crowd converges instead of each guild getting a turn.
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(9), 16 * MIN + 20 * MIN));
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(9), 16 * MIN + 31 * MIN));
    }

    #[test]
    fn the_escalating_quiet_window_saturates_at_the_cap() {
        let mut memory = BotSolicitMemory::default();
        // 15, 30, 60, 120, 240 minutes... then the 4-hour cap holds. Five hours between refusals so
        // each window has fully lapsed before the next one, and the ladder is what is under test.
        let last = 11 * 5 * 60 * MIN;
        for round in 0..12 {
            memory.note_declined(
                player(1),
                SolicitSource::Guild(7),
                round * 5 * 60 * MIN,
                &cfg(),
            );
        }
        let cap = u64::from(cfg().decline_quiet_max_secs) * 1_000;
        // Twelve refusals in, the window is the cap and not `900s << 11` (~5 days).
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(8), last + cap - MIN));
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(8), last + cap + MIN));
    }

    #[test]
    fn a_guild_invite_and_a_charter_offer_share_the_global_quiet() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        // The player sees one stream of popups, so declining a guild also buys quiet from the bot
        // standing next to it waving a charter.
        assert!(!memory.may_solicit(player(1), SolicitSource::Petition(42), 10 * MIN));
    }

    #[test]
    fn a_guild_invite_and_a_charter_offer_keep_separate_source_cooldowns() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        // Guild ids and petition ids are separate id spaces: charter 7 is not guild 7, and must not
        // inherit its refusal once the shared global quiet has passed.
        assert!(memory.may_solicit(player(1), SolicitSource::Petition(7), 16 * MIN));
        assert!(!memory.may_solicit(player(1), SolicitSource::Guild(7), 16 * MIN));
    }

    #[test]
    fn a_decline_is_remembered_per_player_not_globally() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        // One player's refusal must not mute recruitment of everybody else standing nearby.
        assert!(memory.may_solicit(player(2), SolicitSource::Guild(7), MIN));
    }

    #[test]
    #[cfg(feature = "playerbots")]
    fn joining_a_guild_forgets_the_solicitation_memory() {
        let mut memory = BotSolicitMemory::default();
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &cfg());
        memory.forget(player(1));
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(7), MIN));
    }

    #[test]
    fn the_memory_sweeps_expired_entries_once_it_grows() {
        let mut memory = BotSolicitMemory::default();
        for counter in 0..=SOLICIT_SWEEP_THRESHOLD as u64 {
            memory.note_solicited(player(counter), SolicitSource::Guild(7), 0, &cfg());
        }
        assert_eq!(memory.players.len(), SOLICIT_SWEEP_THRESHOLD + 1);
        // A write long after every deadline has passed collects the dead entries, leaving only the
        // one it just made. Without this a long-uptime capital map accumulates them forever.
        let later = 48 * 60 * MIN;
        memory.note_solicited(player(9_999), SolicitSource::Guild(7), later, &cfg());
        assert_eq!(memory.players.len(), 1);
    }

    #[test]
    fn the_sweep_keeps_entries_that_are_still_owed_quiet() {
        let mut memory = BotSolicitMemory::default();
        for counter in 0..=SOLICIT_SWEEP_THRESHOLD as u64 {
            memory.note_declined(player(counter), SolicitSource::Guild(7), 0, &cfg());
        }
        // One hour in, the 24-hour per-source deadlines are all still live: sweeping must not be a
        // way of quietly undoing the fix.
        memory.note_solicited(player(9_999), SolicitSource::Guild(7), 60 * MIN, &cfg());
        assert_eq!(memory.players.len(), SOLICIT_SWEEP_THRESHOLD + 2);
        assert!(!memory.may_solicit(player(0), SolicitSource::Guild(7), 60 * MIN));
    }

    #[test]
    fn zero_durations_restore_the_upstream_free_for_all() {
        let off = BotSocial {
            solicit_quiet_secs: 0,
            decline_quiet_secs: 0,
            decline_quiet_max_secs: 0,
            source_cooldown_secs: 0,
            decline_source_cooldown_secs: 0,
        };
        let mut memory = BotSolicitMemory::default();
        memory.note_solicited(player(1), SolicitSource::Guild(7), 0, &off);
        memory.note_declined(player(1), SolicitSource::Guild(7), 0, &off);
        // The documented off switch: every tier disabled means the ledger never suppresses anything.
        assert!(memory.may_solicit(player(1), SolicitSource::Guild(7), 0));
    }
}
