//! Elwynn Forest: Marshal Haggard's Chest — emptying the chest rouses the Forlorn Spirit
//! that guards it.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/elwynn_forest.cpp`
//! [`go_marshal_haggards_chestAI`].

use shared::ObjectGuid;
use world_core::scripts::{GameObjectScript, go_loot_state};
use world_core::world::{GoSpawnCtx, TempSpawn};

/// The spirit that guards the chest. upstream: `NPC_FORLORN_SPIRIT`.
const NPC_FORLORN_SPIRIT: u32 = 2044;
/// How far from the chest a standing spirit counts as already up. upstream: the `20.0f` of
/// `GetClosestCreatureWithEntry`.
const SPIRIT_SEARCH_RANGE: f32 = 20.0;
/// Where the roused spirit rises. upstream: the `SummonCreature` coordinates.
const SPIRIT_SPAWN: (f32, f32, f32, f32) = (-9_553.513, -1_430.542, 62.377, 4.6077);
/// The spirit lingers five minutes if uncontested. upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 300000`.
const SPIRIT_DESPAWN_MS: u32 = 300_000;

/// upstream: `go_marshal_haggards_chestAI` — the chest emptied (`GO_JUST_DEACTIVATED`) summons the
/// Forlorn Spirit to attack the looter, unless a live one already stands within 20 yd.
pub struct MarshalHaggardsChest;

impl GameObjectScript for MarshalHaggardsChest {
    fn on_loot_state_change(&self, ctx: &mut GoSpawnCtx<'_>, state: u8, user: ObjectGuid) {
        // upstream: `OnLootStateChange` — `if (m_go->GetLootState() == GO_JUST_DEACTIVATED)`.
        if state != go_loot_state::JUST_DEACTIVATED {
            return;
        }
        // upstream: `if (!forlornSpirit || !forlornSpirit->IsAlive())` — the search already skips
        // the dead.
        if ctx
            .nearest_creature(NPC_FORLORN_SPIRIT, SPIRIT_SEARCH_RANGE)
            .is_some()
        {
            return;
        }
        // upstream: `SummonCreature(NPC_FORLORN_SPIRIT, …, TEMPSPAWN_TIMED_OOC_DESPAWN, 300000,
        // true, false)` — an active object — then `spirit->AI()->AttackStart(user)`. The engine
        // hands the looter in as `user` (upstream passes none from the loot release — see
        // UPSTREAM_BUGS.md (Loot release drops the looter from OnLootStateChange)).
        let attack = (user != ObjectGuid::EMPTY).then_some(user);
        let spirit = ctx.summon_creature_at(
            NPC_FORLORN_SPIRIT,
            SPIRIT_SPAWN,
            TempSpawn::timed_ooc(SPIRIT_DESPAWN_MS),
            attack,
        );
        ctx.make_active_object(spirit);
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::go_loot_state;
    use world_core::world::testkit::ScriptHarness;

    use super::{MarshalHaggardsChest, NPC_FORLORN_SPIRIT};

    /// Marshal Haggard's Chest. upstream: the `// Marshal Haggard's Chest ID: 1562` binding.
    const GO_MARSHAL_HAGGARDS_CHEST: u32 = 1562;

    fn harness() -> ScriptHarness {
        ScriptHarness::new()
            .with_gameobject_script(GO_MARSHAL_HAGGARDS_CHEST, Box::new(MarshalHaggardsChest))
    }

    /// Emptying the chest rouses the Forlorn Spirit, an active object, at the looter; opening it
    /// does not. upstream: `elwynn_forest.cpp` `OnLootStateChange` (`GO_JUST_DEACTIVATED` only) —
    /// `SummonCreature(NPC_FORLORN_SPIRIT, …, TEMPSPAWN_TIMED_OOC_DESPAWN, 300000, true, false)` +
    /// `AttackStart(user)`.
    #[tokio::test]
    async fn emptying_the_chest_rouses_the_forlorn_spirit_at_the_looter() {
        // Arrange
        let mut map = harness();
        let player = map.spawn_player();
        let chest = map.spawn_gameobject(GO_MARSHAL_HAGGARDS_CHEST, |_| {});
        let spirit = map.next_summon_guid(NPC_FORLORN_SPIRIT);

        // Act — opened: nothing yet.
        map.set_gameobject_loot_state(chest, go_loot_state::ACTIVATED, player);

        // Assert
        assert!(
            map.summon_requests().is_empty(),
            "opening alone rouses nothing"
        );

        // Act — emptied.
        map.set_gameobject_loot_state(chest, go_loot_state::JUST_DEACTIVATED, player);

        // Assert
        let requests = map.summon_requests();
        let request = requests
            .iter()
            .find(|r| r.entry == NPC_FORLORN_SPIRIT)
            .expect("the spirit is summoned");
        assert_eq!(request.attack, Some(player));
        assert!(map.is_active_object(spirit));
    }

    /// A live spirit within 20 yd keeps a second one from rising. upstream: the
    /// `GetClosestCreatureWithEntry(m_go, NPC_FORLORN_SPIRIT, 20.0f)` guard.
    #[tokio::test]
    async fn a_standing_spirit_keeps_a_second_from_rising() {
        // Arrange
        let mut map = harness();
        let player = map.spawn_player();
        let chest = map.spawn_gameobject(GO_MARSHAL_HAGGARDS_CHEST, |_| {});
        map.spawn_creature(NPC_FORLORN_SPIRIT, |_| {});

        // Act
        map.set_gameobject_loot_state(chest, go_loot_state::JUST_DEACTIVATED, player);

        // Assert
        assert!(map.summon_requests().is_empty());
    }
}
