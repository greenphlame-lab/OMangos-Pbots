//! The bot pull's two map seams: reading and writing the reaction stance of the bot's pet.
//!
//! A bot pull sets its pet passive for the length of the pull and restores the stance it had once
//! the pull ends, so the pet does not run in and body-pull the mob the bot is shooting. upstream:
//! classic/src/modules/PlayerBots/playerbot/strategy/actions/PullActions.cpp `PullStartAction` /
//! `PullEndAction` (`creatureAI->GetReactState()` / `SetReactState`).
//!
//! The read goes through the borrowed sim state, so it answers the same off-thread (decide) and on
//! the map thread. The write needs the live map: the bot tick's decide phase only holds a read-only
//! [`DecideAccess`] view, so the bot host replays a decided stance change in its apply phase through
//! [`LiveMapAccess::live_map_state`], which only the live [`MapState`] answers.

use shared::ObjectGuid;

use crate::pets;
use crate::world::{DecideAccess, MapData, MapState};

/// Reach the live map behind a [`MapAccess`](crate::bot_host::MapAccess), when there is one.
///
/// Every `MapAccess` is one of two things: the live map task ([`MapState`], on the map thread), or the
/// read-only decide view ([`DecideAccess`]) the bot host lends its worker pool. A write that has no
/// recorded-intent form — the pet's reaction stance — is applied by the host on the live map during
/// its apply phase; this is how it reaches it from the `&mut dyn MapAccess` it holds.
pub trait LiveMapAccess {
    /// The live map, or `None` for the decide view (which has none: it only reads a snapshot).
    fn live_map_state(&mut self) -> Option<&mut MapState>;
}

impl LiveMapAccess for MapState {
    fn live_map_state(&mut self) -> Option<&mut MapState> {
        Some(self)
    }
}

impl LiveMapAccess for DecideAccess<'_> {
    fn live_map_state(&mut self) -> Option<&mut MapState> {
        None
    }
}

impl MapData {
    /// The reaction stance (`REACT_PASSIVE` 0 / `REACT_DEFENSIVE` 1 / `REACT_AGGRESSIVE` 2) of the
    /// active pet of `owner`, or `None` when it has no pet. upstream: `CreatureAI::GetReactState`.
    #[must_use]
    pub fn bot_pet_react_state(&self, owner: u64) -> Option<u8> {
        self.controlled
            .pet_of(ObjectGuid::from_raw(owner))
            .map(|state| state.react)
    }
}

impl MapState {
    /// Set the reaction stance of `owner`'s active pet to `state` (clamped to
    /// `REACT_AGGRESSIVE`). Returns whether `owner` has a pet. Only the stance changes — the pet keeps
    /// whatever it is doing, exactly as the bot pull's direct `SetReactState` does (the client's
    /// pet-bar Passive button additionally stops the attack; that is `HandlePetAction`, not this).
    /// upstream: `CreatureAI::SetReactState`, as called by `PullStartAction` / `PullEndAction`.
    pub fn bot_set_pet_react_state(&mut self, owner: u64, state: u8) -> bool {
        let Some(pet) = self.sim.controlled.pet_of_mut(ObjectGuid::from_raw(owner)) else {
            return false;
        };
        pet.react = state.min(pets::REACT_AGGRESSIVE);
        true
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::Instant;

    use super::LiveMapAccess;
    use crate::bot_host::MapAccess;
    use crate::pets;
    use crate::world::harness::TestMap;

    fn give_pet(fixture: &mut TestMap, owner: shared::ObjectGuid) {
        let pet = fixture.spawn_creature(|creature| {
            creature.level = 20;
            creature.health = 500;
            creature.max_health = 500;
        });
        let now = Instant::now();
        fixture.map().sim.controlled.insert_active_pet(
            pet,
            pets::Controlled {
                owner,
                command: pets::COMMAND_FOLLOW,
                react: pets::REACT_DEFENSIVE,
                spells: Vec::new(),
                autocast: Vec::new(),
                teach: Vec::new(),
                spells_disabled_until: now,
                next_follow_at: now,
                next_happiness_at: now,
                next_loyalty_at: now,
                next_focus_at: now,
                last_attack_command_at: None,
                stay_pos: None,
                mode_flags: pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 0,
                    name: "Imp".to_owned(),
                    level: 20,
                    created_by_spell: 688,
                }),
            },
        );
    }

    /// The pull's pet stance round-trips through the live map: read defensive, set passive through
    /// the live-map seam, read passive back, restore.
    #[tokio::test]
    async fn the_pull_sets_and_restores_the_pet_stance_on_the_live_map() {
        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 20);
        give_pet(&mut fixture, owner);
        let raw = owner.raw();

        assert_eq!(
            fixture.map().sim_data().bot_pet_react_state(raw),
            Some(pets::REACT_DEFENSIVE)
        );
        let live = fixture
            .map()
            .live_map_state()
            .expect("the map task is the live map");
        assert!(live.bot_set_pet_react_state(raw, pets::REACT_PASSIVE));
        assert_eq!(
            fixture.map().sim_data().bot_pet_react_state(raw),
            Some(pets::REACT_PASSIVE)
        );
        assert!(
            fixture
                .map()
                .bot_set_pet_react_state(raw, pets::REACT_DEFENSIVE)
        );
        assert_eq!(
            fixture.map().sim_data().bot_pet_react_state(raw),
            Some(pets::REACT_DEFENSIVE)
        );
    }

    /// A bot without a pet has no stance to read or set.
    #[tokio::test]
    async fn a_petless_bot_has_no_pet_stance() {
        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|player| player.level = 20).raw();
        assert_eq!(fixture.map().sim_data().bot_pet_react_state(owner), None);
        assert!(
            !fixture
                .map()
                .bot_set_pet_react_state(owner, pets::REACT_PASSIVE)
        );
    }
}
