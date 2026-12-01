//! World-behaviour helpers the behaviour modules ([`crate::behaviours`]) share: the grind target
//! filter and grind subtree (`grind_mode`, `grind_mob_underfoot` and `grind_nearby` all mount it),
//! the wild-solo pull safety it applies to an ungrouped free bot (design D23), and the pet summon
//! (the `SummonPet` leaf and the `pet summon` command).
pub mod grind;
pub mod pet;
pub mod wild;
