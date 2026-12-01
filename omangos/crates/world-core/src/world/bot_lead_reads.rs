//! The map reads a bot-led dungeon run needs (design §16 D27): which live creature a route's pack
//! spawn is, whether a group member sits (eating or drinking) and where a dead member's body lies
//! when it is on another map. Pure reads over [`MapData`], so the live map and the parallel decide
//! view answer them alike.

use std::sync::OnceLock;
use tokio::time::Instant;

use super::{Entity, MapData, ObjectGuid};

/// The one epoch every map's bot-AI clock ([`MapData::now_ms`]) counts from: the first map's
/// creation. A bot carries its death time (and its other durable stamps) across a map change —
/// the dying tank's body stays in the instance while its ghost runs on the continent — so the two
/// maps' clocks must agree. With an epoch per map an instance opened ten minutes after the
/// continent made a ghost released out of it read its death as ten minutes old on arrival: the
/// run back "gave up" to the spirit healer at once and the bot revived at the graveyard, sick,
/// and died to Moonbrook's Defias on the walk back in.
pub(crate) fn shared_bot_clock_epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// `Unit::IsSitState`: sitting on the ground or on any of the four chair heights — `UNIT_STAND_STATE_SIT`
/// (1), `_SIT_CHAIR` (2) and `_SIT_LOW/MEDIUM/HIGH_CHAIR` (4-6).
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsSitState`
const fn is_sit_state(stand_state: u8) -> bool {
    matches!(stand_state, 1 | 2 | 4 | 5 | 6)
}

impl MapData {
    /// The live creature spawned from `creature.guid` `spawn` on this map, dead or alive, or `None`
    /// when no such spawn is loaded here (a pool that rolled another member, an event spawn that is
    /// not up, a spawn of another map).
    pub(crate) fn creature_for_spawn(&self, spawn: u32) -> Option<u64> {
        self.spawns
            .creature_guids
            .get(&spawn)
            .filter(|guid| self.map.get(**guid).is_some())
            .map(|guid| guid.raw())
    }

    /// The way out of this instance nearest the unit `guid`: `(trigger, x, y, z)` of an
    /// `areatrigger_teleport` whose trigger volume stands on this map and leads off it — the exit
    /// portal a player walks into. `None` on a map without one (or for a unit not here).
    pub(crate) fn instance_exit_near(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        let at = self.map.get(ObjectGuid::from_raw(guid))?.position();
        self.areatrigger_teleports
            .values()
            .filter(|t| t.target.map != self.map_id)
            .filter_map(|t| {
                let (map, x, y, z) = self.dbc.area_trigger_source(t.entry)?;
                (map == self.map_id).then_some((t.entry, x, y, z))
            })
            .min_by(|a, b| {
                let d = |p: &(u32, f32, f32, f32)| (p.1 - at.x).hypot(p.2 - at.y);
                d(a).total_cmp(&d(b))
            })
    }

    /// The live game object spawned from `gameobject.guid` `spawn` on this map, or `None` when it
    /// is not here (a route's door or lever named by its spawn).
    pub(crate) fn gameobject_for_spawn(&self, spawn: u32) -> Option<u64> {
        self.spawns
            .gameobject_guids
            .get(&spawn)
            .filter(|guid| matches!(self.map.get(**guid), Some(Entity::GameObject(_))))
            .map(|guid| guid.raw())
    }

    /// Game object `go`'s `GAMEOBJECT_STATE` (`0` open / active, `1` closed / ready, `2` the
    /// alternative — a destroyed door) and position, or `None` when it is not a game object here.
    pub(crate) fn gameobject_state(&self, go: u64) -> Option<(u8, (f32, f32, f32))> {
        match self.map.get(ObjectGuid::from_raw(go)) {
            Some(Entity::GameObject(object)) => Some((
                object.state,
                (object.position.x, object.position.y, object.position.z),
            )),
            _ => None,
        }
    }

    /// Whether player `guid` sits — on the ground or a chair, as eating and drinking make it.
    /// `false` for a unit that is not a player on this map.
    pub(crate) fn unit_is_sitting(&self, guid: u64) -> bool {
        matches!(
            self.map.get(ObjectGuid::from_raw(guid)),
            Some(Entity::Player(player)) if is_sit_state(player.stand_state)
        )
    }

    /// Where player `guid`'s corpse lies (`map, x, y, z`), wherever that is — the character's own
    /// corpse record, so a ghost released out of an instance knows its body is inside. `None` while
    /// alive or for a unit that is not a player on this map. upstream: `Player::GetCorpse`.
    pub(crate) fn player_corpse_location(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        match self.map.get(ObjectGuid::from_raw(guid)) {
            Some(Entity::Player(player)) => player.corpse,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_sit_state, shared_bot_clock_epoch};

    /// A map opened later (an instance, after the continent) counts its bot clock from the same
    /// epoch, so a ghost's death time read on the continent is as old as it really is.
    #[test]
    fn a_map_opened_later_shares_the_bot_clock_epoch() {
        let continent = shared_bot_clock_epoch();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let instance = shared_bot_clock_epoch();
        assert_eq!(continent, instance);
    }

    #[test]
    fn sitting_is_the_ground_and_every_chair_but_not_kneeling_or_sleeping() {
        for sitting in [1, 2, 4, 5, 6] {
            assert!(is_sit_state(sitting), "stand state {sitting} sits");
        }
        for not_sitting in [0, 3, 7, 8] {
            assert!(
                !is_sit_state(not_sitting),
                "stand state {not_sitting} does not sit"
            );
        }
    }
}
