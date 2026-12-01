//! Pet summoning shared by the `SummonPet` leaf and the `pet summon` chat command. The pet-care
//! behaviour itself (revive, mend, summon, feed) is `behaviours::maintenance::pet_care`.

use crate::bot::class_prefs::{ClassPrefs, WarlockPet};
use crate::bot::state::PlayerClass;
use playerbot_world::{SpellId, UnitHandle, World};

/// The hunter `Call Pet` spell — resummons the dismissed pet. upstream: spell 883.
const CALL_PET: SpellId = SpellId(883);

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
        PlayerClass::Hunter => interface.cast_spell(CALL_PET, bot_handle),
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
