//! Restock ammo at a nearby vendor when low. Gated on the same `AutoVendor` setting as selling — both
//! are "interact with vendors" behaviours. The `RestockAmmo` leaf is a no-op for non-ammo classes and
//! when already well-stocked, so this is cheap to tick.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::engine::bt::Setting;
use playerbot_world::World;

/// The `restock_ammo` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "restock_ammo",
        placements: &[(Tree::Maintenance, 60)],
        build: |_| {
            Node::new(Bt::RestockAmmo)
                .when(Bt::InCombat.not())
                .when(Bt::SettingEnabled(Setting::AutoVendor))
                .every(60_000)
        },
    }
}
