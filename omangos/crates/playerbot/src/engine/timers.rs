use playerbot_world::SpellId;
/// Per-bot combat timers: GCD and per-spell cooldowns.
///
/// Tracked in Rust so BT nodes can check cooldowns without calling into C++.
/// Populated by BT action nodes when spells are cast successfully.
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct BotTimers {
    /// `spell_id` → `server_time_ms` when this spell is next usable
    cooldowns: HashMap<SpellId, u64>,
    /// `server_time_ms` when GCD expires
    gcd_ready_at: u64,
    /// The spell whose cast armed the current GCD, so a cast the server then refused can release
    /// the GCD it never really started (see [`Self::gcd_spell`]).
    gcd_spell: Option<SpellId>,
}

impl BotTimers {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true if the spell is currently on cooldown.
    #[must_use]
    pub fn spell_on_cooldown(&self, spell_id: SpellId, now_ms: u64) -> bool {
        self.cooldowns
            .get(&spell_id)
            .is_some_and(|&ready_at| now_ms < ready_at)
    }

    /// Milliseconds remaining on a spell cooldown (0 if ready).
    #[must_use]
    pub fn cooldown_remaining_ms(&self, spell_id: SpellId, now_ms: u64) -> u32 {
        self.cooldowns.get(&spell_id).map_or(0, |&ready_at| {
            crate::num::truncate_u64_u32(ready_at.saturating_sub(now_ms))
        })
    }

    /// Returns true if GCD is active.
    #[must_use]
    pub fn gcd_active(&self, now_ms: u64) -> bool {
        now_ms < self.gcd_ready_at
    }

    /// Milliseconds remaining on the GCD (0 if ready).
    #[must_use]
    pub fn gcd_remaining_ms(&self, now_ms: u64) -> u64 {
        self.gcd_ready_at.saturating_sub(now_ms)
    }

    /// The spell whose cast armed the GCD that is running at `now_ms`, if one is.
    #[must_use]
    pub fn gcd_spell(&self, now_ms: u64) -> Option<SpellId> {
        self.gcd_spell.filter(|_| self.gcd_active(now_ms))
    }

    /// Called by action nodes when a spell is cast. Arms the GCD for the `gcd_ms` that spell starts
    /// — nothing at all for an off-GCD spell (`gcd_ms == 0`: no `StartRecoveryTime`, or an
    /// on-next-swing ability), which used to lock the whole rotation for 1.5 s like any other cast.
    /// The spell's own cooldown is recorded separately via [`Self::set_cooldown`] with the server's
    /// real duration. upstream: `Player::AddGCD` (no GCD without a recovery time).
    pub fn on_spell_cast(&mut self, spell_id: SpellId, gcd_ms: u32, now_ms: u64) {
        if gcd_ms == 0 {
            return;
        }
        self.gcd_ready_at = now_ms + u64::from(gcd_ms);
        self.gcd_spell = Some(spell_id);
    }

    /// Drop the running GCD — its cast was refused, so no GCD really started.
    pub fn release_gcd(&mut self) {
        self.gcd_ready_at = 0;
        self.gcd_spell = None;
    }

    /// Called when we know the exact cooldown duration (from C++ `spell_cooldown_ms`).
    pub fn set_cooldown(&mut self, spell_id: SpellId, duration_ms: u32, now_ms: u64) {
        if duration_ms > 0 {
            self.cooldowns
                .insert(spell_id, now_ms + u64::from(duration_ms));
        }
    }

    /// Advance timers by `elapsed_ms`. Cleans up expired entries.
    pub fn advance(&mut self, now_ms: u64) {
        self.cooldowns.retain(|_, ready_at| *ready_at > now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spell_not_on_cooldown_initially() {
        let t = BotTimers::new();
        assert!(!t.spell_on_cooldown(SpellId(1), 1000));
    }

    #[test]
    fn spell_on_cooldown_after_set() {
        let mut t = BotTimers::new();
        t.set_cooldown(SpellId(1), 5000, 1000); // ready at 6000
        assert!(t.spell_on_cooldown(SpellId(1), 3000));
        assert!(!t.spell_on_cooldown(SpellId(1), 6001));
    }

    #[test]
    fn gcd_active_after_cast() {
        let mut t = BotTimers::new();
        t.on_spell_cast(SpellId(1), 1500, 1000); // gcd_ready_at = 2500
        assert!(t.gcd_active(2000));
        assert!(!t.gcd_active(2501));
    }

    #[test]
    fn an_off_gcd_spell_does_not_arm_the_gcd() {
        let mut t = BotTimers::new();
        t.on_spell_cast(SpellId(1), 0, 1000);
        assert!(!t.gcd_active(1001));
        assert_eq!(t.gcd_spell(1001), None);
    }

    #[test]
    fn the_gcd_runs_for_the_spells_own_recovery_time() {
        let mut t = BotTimers::new();
        t.on_spell_cast(SpellId(1), 1000, 1000); // a 1 s rogue/cat GCD
        assert!(t.gcd_active(1999));
        assert!(!t.gcd_active(2000));
    }

    #[test]
    fn advance_clears_expired_cooldowns() {
        let mut t = BotTimers::new();
        t.set_cooldown(SpellId(1), 100, 1000); // expires at 1100
        t.advance(1200);
        assert!(!t.spell_on_cooldown(SpellId(1), 1200));
    }
}
