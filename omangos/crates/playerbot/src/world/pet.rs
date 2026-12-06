//! Pet summoning shared by the `SummonPet` leaf and the `pet summon` chat command. The pet-care
//! behaviour itself (revive, mend, summon, feed) is `behaviours::maintenance::pet_care`.

use crate::bot::class_prefs::{ClassPrefs, WarlockPet};
use crate::bot::state::PlayerClass;
use playerbot_world::{SpellId, UnitHandle, World};

/// The hunter `Call Pet` spell — resummons the dismissed pet. upstream: spell 883.
const CALL_PET: SpellId = SpellId(883);
/// The hunter `Revive Pet` spell — brings back a dead pet, the one stored dead in `character_pet`
/// too. upstream: spell 982.
const REVIVE_PET: SpellId = SpellId(982);

/// The demons a warlock falls back to, in order, when its preferred one can't be summoned (unknown,
/// or no Soul Shard for the Voidwalker): the Voidwalker, then the always-known Imp. upstream:
/// `WarlockPetPveStrategy` — "summon voidwalker" (`ACTION_NORMAL + 1`) over "summon imp", each an
/// action whose `isPossible` fails when the spell is unknown or its reagent missing.
const WARLOCK_PET_FALLBACK: [WarlockPet; 2] = [WarlockPet::Voidwalker, WarlockPet::Imp];

/// Casts the bot's pet summon: a warlock's configured demon (then the Voidwalker, then the Imp —
/// see [`WARLOCK_PET_FALLBACK`]), or a hunter's Call Pet. Returns whether a summon cast started.
/// The demon choice is bot config (`ClassPrefs`), so this lives in the AI, not the `World` seam.
/// Shared by the `SummonPet` behaviour leaf and the `pet summon` chat command.
pub fn cast_pet_summon<W: World + 'static>(
    class: PlayerClass,
    class_prefs: &ClassPrefs,
    interface: &mut W,
    bot_handle: UnitHandle,
) -> bool {
    match class {
        PlayerClass::Warlock => {
            let preferred = class_prefs.as_warlock().and_then(|prefs| prefs.pet);
            preferred
                .into_iter()
                .chain(
                    WARLOCK_PET_FALLBACK
                        .into_iter()
                        .filter(|pet| Some(*pet) != preferred),
                )
                .any(|pet| interface.cast_spell(pet.summon_spell(), bot_handle))
        }
        // A pet that died and was stored dead (a zone change, a logout) is not out to revive, and
        // Call Pet on it is refused ("Your pet is dead"): the server's refusal of the last Call
        // Pet turns the next try into Revive Pet, whose effect loads the stored corpse and raises
        // it. Before, the bot called and was refused every tick and fought on without its pet (S's
        // Nongu in Scarlet Monastery, Dec 6: Hobpaw stored at 0 health). upstream: PlayerBots
        // `CastRevivePetAction` ("revive pet" when the pet is dead) — the call / revive pair.
        PlayerClass::Hunter => {
            let spell =
                if interface.cast_recently_refused(CALL_PET) && interface.knows_spell(REVIVE_PET) {
                    REVIVE_PET
                } else {
                    CALL_PET
                };
            interface.cast_spell(spell, bot_handle)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::PlayerSpec;
    use playerbot_world::{MockEvent, MockWorld};

    fn first_summon(spec: PlayerSpec) -> Option<SpellId> {
        let mut world = MockWorld::default();
        let prefs = ClassPrefs::default_for(PlayerClass::Warlock, spec);
        assert!(cast_pet_summon(PlayerClass::Warlock, &prefs, &mut world, 1));
        world.events().iter().find_map(|event| match event {
            MockEvent::CastSpell { spell, .. } => Some(*spell),
            _ => None,
        })
    }

    /// S's Nongu, Dec 6: Hobpaw was stored dead, every Call Pet was refused, and the hunter fought
    /// on without it. Once the server refuses the call, the hunter casts Revive Pet instead.
    #[test]
    fn a_hunter_whose_call_pet_was_refused_revives_it() {
        let cast = |world: &MockWorld| {
            world.events().iter().find_map(|event| match event {
                MockEvent::CastSpell { spell, .. } => Some(*spell),
                _ => None,
            })
        };
        let prefs = ClassPrefs::default_for(PlayerClass::Hunter, PlayerSpec::HunterBeastMastery);
        let mut world = MockWorld::builder().knows_spell(REVIVE_PET.0).build();
        assert!(cast_pet_summon(PlayerClass::Hunter, &prefs, &mut world, 1));
        assert_eq!(cast(&world), Some(CALL_PET), "a first try calls the pet");

        let mut world = MockWorld::builder()
            .knows_spell(REVIVE_PET.0)
            .cast_refused(CALL_PET.0)
            .build();
        assert!(cast_pet_summon(PlayerClass::Hunter, &prefs, &mut world, 1));
        assert_eq!(
            cast(&world),
            Some(REVIVE_PET),
            "a refused call turns into a revive"
        );
    }

    /// A solo warlock's demon is the Voidwalker (it tanks the fight), whatever the spec but
    /// demonology's Felguard — the PvE pet strategy, not the Felhunter a PvP warlock takes.
    #[test]
    fn a_solo_warlock_summons_its_voidwalker() {
        assert_eq!(
            first_summon(PlayerSpec::WarlockAffliction),
            Some(WarlockPet::Voidwalker.summon_spell())
        );
        assert_eq!(
            first_summon(PlayerSpec::WarlockDestruction),
            Some(WarlockPet::Voidwalker.summon_spell())
        );
    }
}
