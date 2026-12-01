/// Non-combat behavior — buff execution.
///
/// Follow, consumables (eat/drink), and looting are now handled by
/// `engine::bt::Bt` variants. This module owns only the buff execution
/// machinery; per-class buff lists live in `crate::classes::<class>::BUFFS`
/// alongside the rotation code that owns that knowledge.
pub mod buffing;

pub use buffing::{BuffTarget, GroupBuff};
