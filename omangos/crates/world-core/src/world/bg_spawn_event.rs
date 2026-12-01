//! The battleground creature spawn-event machinery: `creature_battleground` and the
//! `SpawnEvent(event1, event2, spawn)` state machine it feeds.
//!
//! A battleground map's DB spawns include *every* variant of every event-driven NPC at once: both
//! factions' spirit guides at every Arathi Basin node, both factions' graveyard defenders at every
//! Alterac Valley graveyard, all three mine-owner sets. Which of them are actually standing there is
//! not a property of the spawn — it is a property of the match. `creature_battleground` tags each
//! such spawn with an `(event1, event2)` pair, at most one `event2` per `event1` is *active* at a
//! time, and only the active one's creatures are on the field.
//!
//! For Arathi Basin and Alterac Valley `event1` is the node and `event2` encodes who owns it, so
//! capturing a node is literally what swaps one faction's stablehands and spirit guide for the
//! other's. Without this the whole table is inert and both factions stand at every node at once,
//! which is not merely cosmetic: the spirit-healer flow keys on a real spirit-guide guid.
//!
//! The gameobject half of the same upstream mechanism (`gameobject_battleground` → the node banners)
//! is handled per-mode in [`battlegrounds`](super::battlegrounds) by keeping off-field copies of the
//! banner objects; this module is the creature half, and it keeps the creature spawns *dormant* on
//! the map task instead (the same parking the game-event spawn overrides use), because a creature is
//! far more than its position.
//!
//! upstream: classic/src/game/BattleGround/BattleGround.cpp [`BattleGround::SpawnEvent`,
//! `BattleGround::OnObjectDBLoad`, `BattleGround::ChangeBgCreatureSpawnState`,
//! `BattleGround::IsActiveEvent`] + classic/src/game/BattleGround/BattleGroundMgr.cpp
//! [`BattleGroundMgr::LoadBattleEventIndexes`].

use std::collections::HashMap;

use sqlx::PgPool;
use tokio::time::Instant;

use super::MapState;

/// The "no event" sentinel an `event1`/`event2` slot carries when nothing is active. A row carrying
/// it in either column is not an event at all and is skipped at load.
/// upstream: `BG_EVENT_NONE` (255).
pub(crate) const BG_EVENT_NONE: u8 = 255;

/// One battleground's event-driven creature spawns and which event of each family is live.
///
/// Held by the shared battleground framework (one per match), because upstream holds both maps on
/// the `BattleGround` base class rather than on a mode.
#[derive(Default)]
pub(crate) struct BgEventCreatures {
    /// The DB spawn counters tagged with each `(event1, event2)`, from `creature_battleground`.
    /// upstream: `m_eventObjects[MAKE_PAIR32(event1, event2)].creatures`.
    by_event: HashMap<(u8, u8), Vec<u32>>,
    /// The one `event2` currently active for each `event1`. Absent means nothing of that family has
    /// ever been spawned; [`BG_EVENT_NONE`] means it was spawned and then despawned.
    /// upstream: `m_activeEvents`.
    active: HashMap<u8, u8>,
}

impl BgEventCreatures {
    /// Whether `(event1, event2)` is the live event of its family. upstream:
    /// `BattleGround::IsActiveEvent`.
    pub(crate) fn is_active(&self, event1: u8, event2: u8) -> bool {
        self.active_event(event1) == Some(event2)
    }

    /// Which `event2` of the `event1` family is live, if any. upstream: reading `m_activeEvents`
    /// directly, as `BattleGroundAV::PopulateNode`'s despawn arm effectively does.
    pub(crate) fn active_event(&self, event1: u8) -> Option<u8> {
        self.active.get(&event1).copied()
    }

    /// Marks `(event1, event2)` live *without* touching the field, for the match's opening state.
    ///
    /// Upstream's `Reset` / `InitializeNode` assign `m_activeEvents[...]` directly rather than
    /// calling `SpawnEvent`, precisely because they run before the map's spawns have loaded: the
    /// creatures are then filtered on the way in by `OnObjectDBLoad`, which despawns whatever is not
    /// already active. [`Self::register`] is that filter, so every seed must be in place before it
    /// runs. upstream: `BattleGroundAV::Reset` + `BattleGroundAV::InitializeNode`'s direct
    /// `m_activeEvents[...] = ...` assignments.
    pub(crate) fn seed_active(&mut self, event1: u8, event2: u8) {
        self.active.insert(event1, event2);
    }

    /// Registers one `creature_battleground` spawn and, if its event is not among the seeded active
    /// ones, takes it off the field at once. upstream: `BattleGround::OnObjectDBLoad(Creature*)`.
    pub(crate) fn register(&mut self, world: &mut MapState, counter: u32, event1: u8, event2: u8) {
        if event1 == BG_EVENT_NONE {
            return;
        }
        self.by_event
            .entry((event1, event2))
            .or_default()
            .push(counter);
        if !self.is_active(event1, event2) {
            world.deactivate_creature(counter);
        }
    }

    /// Spawns or despawns one event's creatures.
    ///
    /// Spawning an event first despawns whatever of the same family was live — that "will
    /// automatically despawn other events" recursion is the entire point of the mechanism, and it is
    /// what makes a captured node swap one faction's NPCs for the other's rather than stacking them.
    /// A redundant call (spawn what is already up, despawn what is already down) is a no-op, as is
    /// any call naming [`BG_EVENT_NONE`] as the event.
    ///
    /// upstream: `BattleGround::SpawnEvent`.
    pub(crate) fn spawn_event(
        &mut self,
        world: &mut MapState,
        event1: u8,
        event2: u8,
        spawn: bool,
        now: Instant,
    ) {
        if event2 == BG_EVENT_NONE
            || (spawn && self.is_active(event1, event2))
            || (!spawn && !self.is_active(event1, event2))
        {
            return;
        }
        if spawn {
            // The family's previous holder steps down first. Upstream reads `m_activeEvents[event1]`
            // through `std::map::operator[]`, which default-constructs a 0 for a family that has
            // never been set; the recursive call then no-ops on it, since nothing of that family is
            // on the field before its first spawn.
            let previous = self.active.get(&event1).copied().unwrap_or(0);
            self.spawn_event(world, event1, previous, false, now);
            self.active.insert(event1, event2);
        } else {
            self.active.insert(event1, BG_EVENT_NONE);
        }
        let Some(counters) = self.by_event.get(&(event1, event2)) else {
            return;
        };
        let counters = counters.clone();
        for counter in counters {
            if spawn {
                world.spawn_bg_event_creature(counter, now);
            } else {
                // upstream: `ChangeBgCreatureSpawnState(guid, RESPAWN_ONE_DAY)` — gone for the rest
                // of the match, so it is parked dormant rather than put on a respawn timer.
                world.deactivate_creature(counter);
            }
        }
    }
}

/// Reads `creature_battleground` for one battleground map: every event-tagged creature spawn that
/// actually lives on it, as `(db spawn counter, event1, event2)`, with the rows whose event columns
/// are [`BG_EVENT_NONE`] dropped — those are not events at all.
///
/// This is a runtime `sqlx::query_as`, not the compile-time-checked macro, so the offline `.sqlx`
/// cache is untouched; the column types are pinned instead by
/// `the_battleground_event_query_decodes_against_the_live_schema`. `creature_battleground.guid` is a
/// **bigint** and both event columns are **smallint** — decoding either width wrong returns no rows
/// and no error, which would leave the whole mechanism silently inert (its exact pre-port state).
///
/// upstream: the `creature_battleground` half of `BattleGroundMgr::LoadBattleEventIndexes`. The
/// reference loads both event tables for the whole world at startup and outer-joins
/// `battleground_events` purely to log undescribed / undelivered events; this port loads them per
/// battleground map as that map's task starts, so the filter is by map and the descriptive join —
/// which contributes nothing but log lines — is left out. The reference's "guid does not exist"
/// diagnostic becomes the inner join: a row naming a spawn this map does not have simply is not
/// returned.
pub(crate) async fn load_event_rows(
    pool: &PgPool,
    map_id: u32,
) -> Result<Vec<(u32, u8, u8)>, sqlx::Error> {
    let db_map = i32::try_from(map_id).unwrap_or(0);
    let rows: Vec<(i64, i16, i16)> = sqlx::query_as(
        "SELECT cb.guid, cb.event1, cb.event2 \
         FROM vanilla.creature_battleground cb \
         JOIN vanilla.creature c ON c.guid = cb.guid \
         WHERE c.map = $1 \
         ORDER BY cb.event1, cb.event2, cb.guid",
    )
    .bind(db_map)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(guid, event1, event2)| {
            let counter = u32::try_from(guid).ok()?;
            let event1 = u8::try_from(event1).ok()?;
            let event2 = u8::try_from(event2).ok()?;
            // upstream: `if (fields[2] == BG_EVENT_NONE || fields[3] == BG_EVENT_NONE) continue;`
            if event1 == BG_EVENT_NONE || event2 == BG_EVENT_NONE {
                return None;
            }
            Some((counter, event1, event2))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{BG_EVENT_NONE, BgEventCreatures};

    /// `SpawnEvent` is a *swap*, not an add: bringing one event of a family up must take the one
    /// that was up down. This is the whole reason a captured node shows one faction's spirit guide
    /// rather than both. Exercised on the bookkeeping alone (the field half needs a live map).
    #[test]
    fn spawning_an_event_retires_the_previous_holder_of_its_family() {
        let mut events = BgEventCreatures::default();
        // Arathi Basin's Stables (event1 0) held by the Alliance (event2 3).
        events.seed_active(0, 3);
        assert!(events.is_active(0, 3));
        assert!(!events.is_active(0, 4));
        // The Horde takes it: the Alliance event is no longer live, and only one is.
        events.seed_active(0, 4);
        assert!(events.is_active(0, 4));
        assert!(
            !events.is_active(0, 3),
            "both factions' node NPCs must never be active at once"
        );
        // A different node is a different family and is untouched.
        assert!(!events.is_active(1, 4));
    }

    /// A despawned family leaves [`BG_EVENT_NONE`] behind rather than an absent entry, so nothing is
    /// mistaken for active. upstream: the `m_activeEvents[event1] = BG_EVENT_NONE` despawn arm.
    #[test]
    fn a_retired_family_holds_the_none_sentinel() {
        let mut events = BgEventCreatures::default();
        events.seed_active(63, BG_EVENT_NONE);
        assert!(!events.is_active(63, 0), "a captain's fires start unlit");
        assert!(events.is_active(63, BG_EVENT_NONE));
    }

    /// [`super::load_event_rows`] is a runtime `sqlx::query_as`, so nothing offline verifies that
    /// `creature_battleground.guid` really is a `bigint` and `event1`/`event2` `smallint`s. A wrong
    /// width there returns zero rows and no error — the whole spawn-event mechanism would go back to
    /// being inert, with every faction's node NPCs standing together, and no log line would say so.
    /// This runs the real statement against the three battleground maps.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_battleground_event_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        for map_id in [30u32, 489, 529] {
            let rows = super::load_event_rows(&pool, map_id).await?;
            let census: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM vanilla.creature_battleground cb \
                 JOIN vanilla.creature c ON c.guid = cb.guid \
                 WHERE c.map = $1 AND cb.event1 <> 255 AND cb.event2 <> 255",
            )
            .bind(i32::try_from(map_id).unwrap_or(0))
            .fetch_one(&pool)
            .await?;
            assert_eq!(
                i64::try_from(rows.len()).unwrap_or(i64::MAX),
                census,
                "every event row on map {map_id} must survive the decode",
            );
            assert!(
                census > 0,
                "map {map_id} is a battleground: it must have event creatures",
            );
        }
        Ok(())
    }
}
