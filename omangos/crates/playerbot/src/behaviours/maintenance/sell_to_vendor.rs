//! Vendor behaviour — sell grey/white items at nearby vendors, out of combat, when auto-vendor is on
//! and there is something to sell.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::engine::bt::Setting;
use playerbot_world::World;

/// The `sell_to_vendor` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "sell_to_vendor",
        placements: &[(Tree::Maintenance, 70)],
        build: |_| {
            Node::new(Bt::VendorSellGrey)
                .when(Bt::InCombat.not())
                .when(Bt::SettingEnabled(Setting::AutoVendor))
                .when(Bt::HasSellableItems)
                .every(60_000)
        },
    }
}
