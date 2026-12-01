//! Per-map corpse / death-timer state, extracted from [`MapState`](super::MapState).
//!
//! The player-death → corpse → bones → reclaim lifecycle plus the creature corpse-decay timers,
//! grouped into one owned sub-struct. Pure data grouping; the death/repop/reclaim handlers and the
//! corpse-decay tick stay on `MapState`. Byte-identical — the fields and their docs move verbatim.
//! Field-grouping is layout-only, so the hot tick paths that read these (corpse decay, death timers)
//! keep the same access cost.

use std::collections::HashMap;
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::{PlayerCorpse, Position};

/// The looting grace a corpse is guaranteed once its loot is opened, and the floor an emptied
/// corpse decays at. upstream: `MINIMUM_LOOTING_TIME` (`m_corpseAccelerationDecayDelay`).
const MINIMUM_LOOTING_TIME: Duration = Duration::from_mins(2);

/// A map's corpse & death-timer state.
pub(crate) struct CorpseState {
    /// Where each dead/ghost player's corpse lies.
    pub(crate) corpses: HashMap<ObjectGuid, PlayerCorpse>,
    /// Decaying bones left behind when a resurrected player's corpse was *not* reclaimed: keyed by
    /// the bones' own corpse guid (the owner is alive again, so they are no longer in `corpses`).
    /// upstream: `ObjectAccessor::ConvertCorpseForPlayer` spawning a `CORPSE_BONES`.
    pub(crate) bones: HashMap<ObjectGuid, Bones>,
    /// Monotonic counter for bones corpse guids, seeded high so it never collides with a resurrectable
    /// corpse guid (those reuse the owner's low character-id counter). upstream:
    /// `ObjectMgr::GenerateCorpseLowGuid`.
    pub(crate) guid_counter: u32,
    /// When each ghost may reclaim its corpse: `release time + reclaim delay`. A reclaim before
    /// this is rejected server-side. upstream: `Corpse::GetGhostTime` + `GetCorpseReclaimDelay`
    /// (in-session only — the persisted ghost time is a relog-survival follow-up).
    pub(crate) reclaim_at: HashMap<ObjectGuid, Instant>,
    /// When each dead-but-unreleased player is force-released to the graveyard (death + 6 min on
    /// open-world maps). upstream: `Player::m_deathTimer` → `Player::Update`'s repop on expiry.
    pub(crate) death_timers: HashMap<ObjectGuid, Instant>,
    /// Slain plain creatures whose corpse is still on the map, mapped to when it decays (the body is
    /// then removed while its respawn proceeds independently).
    /// upstream: `Creature`'s `m_corpseExpirationTime` (`Corpse.Decay.*`).
    pub(crate) decay: HashMap<ObjectGuid, Instant>,
}

impl Default for CorpseState {
    fn default() -> Self {
        Self {
            corpses: HashMap::new(),
            bones: HashMap::new(),
            // Seeded high so a fresh bones guid never collides with a resurrectable corpse guid
            // (those reuse the owner's low character-id counter). upstream:
            // `ObjectMgr::GenerateCorpseLowGuid`.
            guid_counter: 0x4000_0000,
            reclaim_at: HashMap::new(),
            death_timers: HashMap::new(),
            decay: HashMap::new(),
        }
    }
}

impl CorpseState {
    /// A fresh corpse-guid counter for a bones object (the owner's counter is taken by the
    /// resurrectable corpse it replaces). upstream: `ObjectMgr::GenerateCorpseLowGuid`.
    pub(crate) fn next_corpse_counter(&mut self) -> u32 {
        self.guid_counter = self.guid_counter.wrapping_add(1);
        self.guid_counter
    }

    /// Brings a corpse's decay forward to the minimum looting grace (2 minutes) once its loot is
    /// emptied, so a picked-clean body does not linger to its respawn. No-op for a corpse with no
    /// decay scheduled (group/pooled) or one already due sooner. upstream:
    /// `Creature::ReduceCorpseDecayTimer` (`MINIMUM_LOOTING_TIME`).
    pub(crate) fn accelerate_corpse_decay(&mut self, guid: ObjectGuid) {
        if let Some(at) = self.decay.get_mut(&guid) {
            let soon = Instant::now() + MINIMUM_LOOTING_TIME;
            if *at > soon {
                *at = soon;
            }
        }
    }

    /// A player opened this corpse's loot: its decay is pushed out to at least the minimum looting
    /// time from now, so the body cannot vanish under an open window. A corpse with longer left
    /// keeps its own expiry; one with no decay scheduled is untouched.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::InspectingLoot` (:2805-2815),
    /// called from classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1503-1504)
    pub(crate) fn inspecting_loot(&mut self, guid: ObjectGuid) {
        if let Some(at) = self.decay.get_mut(&guid) {
            let floor = Instant::now() + MINIMUM_LOOTING_TIME;
            if *at < floor {
                *at = floor;
            }
        }
    }

    /// Brings a spent corpse's decay all the way forward, so the body is removed at the next
    /// update instead of waiting out even the looting grace — a corpse whose hide has been taken
    /// has nothing left to offer anyone. Like [`Self::accelerate_corpse_decay`], a no-op for a
    /// corpse with no decay scheduled (group/pooled bodies are removed by their own re-selection).
    /// upstream: `Creature::SetLootStatus`'s `m_corpseExpirationTime = TimePoint()` on
    /// `CREATURE_LOOT_STATUS_SKINNED`.
    pub(crate) fn expire_corpse_now(&mut self, guid: ObjectGuid) {
        if let Some(at) = self.decay.get_mut(&guid) {
            let now = Instant::now();
            if *at > now {
                *at = now;
            }
        }
    }

    /// The [`PlayerCorpse`] snapshot for a corpse-class guid, whether it is a resurrectable corpse
    /// (keyed by owner) or decaying bones (keyed by its own guid).
    ///
    /// This is the port's `Map::GetCorpse`: the one lookup that turns a `HIGHGUID_CORPSE` guid off
    /// the wire into the body it names. upstream: `Map::GetCorpse` (`ObjectAccessor`'s corpse store).
    pub(crate) fn corpse_or_bones(&self, guid: ObjectGuid) -> Option<&PlayerCorpse> {
        self.corpses
            .values()
            .find(|corpse| corpse.guid == guid)
            .or_else(|| self.bones.get(&guid).map(|bones| &bones.corpse))
    }

    /// [`Self::corpse_or_bones`] for a caller that has to write the body back — the corpse flag
    /// fields the loot path takes `CORPSE_DYNFLAG_LOOTABLE` off once the insignia has been stripped.
    pub(crate) fn corpse_or_bones_mut(&mut self, guid: ObjectGuid) -> Option<&mut PlayerCorpse> {
        if let Some(corpse) = self.corpses.values_mut().find(|corpse| corpse.guid == guid) {
            return Some(corpse);
        }
        self.bones.get_mut(&guid).map(|bones| &mut bones.corpse)
    }
}

/// Decaying bones: a player corpse that was converted to `CORPSE_BONES` (the owner resurrected
/// without reclaiming). Lingers in the world until `decay_at`, then despawns. In a battleground the
/// bones can hold lootable insignia for the enemy who stripped them. upstream: the `CORPSE_BONES`
/// half of `ObjectAccessor::ConvertCorpseForPlayer` + `Corpse::IsExpired` (60-minute bones life).
pub(crate) struct Bones {
    /// The bones' corpse snapshot (flags carry `CORPSE_FLAG_BONES`; equipment is cleared).
    pub(crate) corpse: PlayerCorpse,
    /// When the bones despawn from the world.
    pub(crate) decay_at: Instant,
}

/// A pending resurrect offer awaiting the dead player's accept. upstream: `Player`'s
/// `m_resurrectGuid`/`m_resurrectHealth`/`m_resurrectMana`/`m_resurrect{Map,X,Y,Z}`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResurrectRequest {
    /// Who offered the rez (the accept must name this guid).
    pub(crate) caster: ObjectGuid,
    /// Health to revive with (capped at max).
    pub(crate) health: u32,
    /// Mana to revive with (capped at max).
    pub(crate) mana: u32,
    /// Where the player revives (the caster's position).
    pub(crate) position: Position,
}

/// How close a level `observer_level` unit must be to notice a stealther of `strength` —
/// The corpse-reclaim delay in seconds for a death-expire window: 30 / 60 / 120 by the recent-death
/// count `(death_expire_time - min(now, death_expire_time)) / DEATH_EXPIRE_STEP`, clamped to
/// `MAX_DEATH_COUNT - 1`. upstream: `getCorpseReclaimDelayHelper`.
pub(crate) fn corpse_reclaim_delay_secs(death_expire_time: i64, now: i64) -> u64 {
    /// `DEATH_EXPIRE_STEP` (5 minutes).
    const STEP: i64 = 5 * 60;
    let t = now.min(death_expire_time);
    match ((death_expire_time - t) / STEP).clamp(0, 2) {
        0 => 30,
        1 => 60,
        _ => 120,
    }
}

/// The flat durability points a `fraction` (0..=1) durability-percent loss strips from an item with
/// `max_durability`, never less than one (the reference always docks at least a point on a loss).
/// upstream: `Player::DurabilityLoss`'s `uint32(maxDurability * percent)` with the `pDurabilityLoss
/// == 0 -> 1` floor applied at the call sites.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small positive fraction of a small durability field"
)]
pub(crate) fn durability_pct_loss(max_durability: u32, fraction: f64) -> u32 {
    ((f64::from(max_durability) * fraction) as u32).max(1)
}

/// The health/mana a `SPELL_EFFECT_SELF_RESURRECT` restores. A negative `damage` is the flat case
/// (`health = -damage`, `mana = misc`); a non-negative one is the percentage case (`damage`% of the
/// caster's maxima, mana only when the caster has a mana pool).
///
/// upstream: `Spell::EffectSelfResurrect` (the `damage < 0` flat / `else` percent split).
pub(crate) fn self_resurrect_vitals(
    damage: i32,
    misc: i32,
    max_health: u32,
    max_power: u32,
    has_mana: bool,
) -> (u32, u32) {
    if damage < 0 {
        (
            u32::try_from(-damage).unwrap_or(0),
            u32::try_from(misc).unwrap_or(0),
        )
    } else {
        let pct = u32::try_from(damage).unwrap_or(0);
        let mana = if has_mana {
            max_power.saturating_mul(pct) / 100
        } else {
            0
        };
        (max_health.saturating_mul(pct) / 100, mana)
    }
}
