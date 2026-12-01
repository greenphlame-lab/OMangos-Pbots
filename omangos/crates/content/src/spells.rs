//! Native ports of the CMaNGOS per-class `SpellScript`/`AuraScript` handlers.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/*.cpp — the per-class custom
//! spell behaviour (the Judgement system, Execute, Shatter, the ward absorbs, …), each bound by
//! spell id via [`world_core::scripts::ScriptRegistry`]. One module per class, mirroring the C++
//! `ClassScripts/<Class>.cpp` files.

use world_core::scripts::ScriptRegistry;

mod druid;
mod hunter;
mod mage;
mod paladin;
mod priest;
mod rogue;
mod shaman;
mod warlock;
mod warrior;

/// Registers every class spell/aura script with the world's [`ScriptRegistry`].
pub fn register(registry: &mut ScriptRegistry) {
    druid::register(registry);
    hunter::register(registry);
    mage::register(registry);
    paladin::register(registry);
    priest::register(registry);
    rogue::register(registry);
    shaman::register(registry);
    warlock::register(registry);
    warrior::register(registry);
}
