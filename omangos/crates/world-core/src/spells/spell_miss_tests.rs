//! The hand-written goldens for [`super::spell_miss`].
//!
//! Every one of the twelve values by number, read off `SharedDefines.h` a second time. The table is
//! small enough that a full pin costs nothing, and the failure it guards against is silent: a
//! wrong byte shows the player the wrong combat-log word and nothing else breaks.
//!
//! upstream: classic/src/game/Globals/SharedDefines.h `enum SpellMissInfo` (:483-497)

use super::SpellMiss;

/// `SPELL_MISS_NONE` 0 … `SPELL_MISS_REFLECT` 11, in the reference's own order.
#[test]
fn the_reference_values() {
    for (name, miss, want) in [
        ("NONE", SpellMiss::NONE, 0),
        ("MISS", SpellMiss::MISS, 1),
        ("RESIST", SpellMiss::RESIST, 2),
        ("DODGE", SpellMiss::DODGE, 3),
        ("PARRY", SpellMiss::PARRY, 4),
        ("BLOCK", SpellMiss::BLOCK, 5),
        ("EVADE", SpellMiss::EVADE, 6),
        ("IMMUNE", SpellMiss::IMMUNE, 7),
        ("IMMUNE2", SpellMiss::IMMUNE2, 8),
        ("DEFLECT", SpellMiss::DEFLECT, 9),
        ("ABSORB", SpellMiss::ABSORB, 10),
        ("REFLECT", SpellMiss::REFLECT, 11),
    ] {
        assert_eq!(miss.get(), want, "SPELL_MISS_{name} is {want}");
    }
}
