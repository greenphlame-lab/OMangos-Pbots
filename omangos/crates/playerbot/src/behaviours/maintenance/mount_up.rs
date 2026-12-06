//! Mount/dismount behaviour.
//!
//! A bot with a human master mirrors the master's mount state. A masterless bot (random/solo) mounts
//! on its own initiative when travelling — outdoors and out of combat — like a real player, rather than
//! only ever running.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Setting;
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `mount_up` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "mount_up",
        placements: &[(Tree::Maintenance, 80)],
        build: |_| {
            Node::new(Sel!(
                // Dismount when mounted and we shouldn't be: in combat or indoors
                // (anyone), or — only for a mastered bot — the master has dismounted.
                // The master-dismount clause is gated on HasMaster so a masterless bot
                // isn't instantly dismounted by `MasterIsMounted.not()` (always true
                // when there's no master).
                Seq!(
                    Bt::IsMounted,
                    Sel!(
                        Bt::InCombat,
                        Bt::IsIndoor,
                        Seq!(Bt::HasOtherMaster, Bt::MasterIsMounted.not())
                    ),
                    Bt::Dismount,
                ),
                // Mastered bot: mount when the master mounts.
                Seq!(
                    Bt::IsMounted.not(),
                    Bt::InCombat.not(),
                    Bt::IsIndoor.not(),
                    Bt::MasterIsMounted,
                    Bt::SettingEnabled(Setting::AutoMount),
                    eating().not(),
                    Bt::MountUp,
                ),
                // Masterless (or `.bot self` Auto) bot: mount up to get around, like a real player.
                // Outdoors, out of combat, AutoMount on. `MountUp` no-ops (Failure) if the bot
                // has no mount (e.g. too low level), so low-level bots just run. Not while
                // it stands at an errand counter or loiters in town (D24): that business is
                // done on foot.
                Seq!(
                    Bt::IsMounted.not(),
                    Bt::HasOtherMaster.not(),
                    Bt::InCombat.not(),
                    Bt::IsIndoor.not(),
                    Bt::SettingEnabled(Setting::AutoMount),
                    crate::behaviours::free_time::rpg_town::dwelling().not(),
                    eating().not(),
                    Bt::MountUp,
                ),
            ))
        },
    }
}

/// Whether the bot sits mid-meal. Mounting stands it up and ends the food/drink aura, so the item
/// is wasted — the live report: "bot drinks water for mana and sits immediately up, breaking drink
/// status and wasting water". upstream: the drink's wait holds the AI until the drink is over.
fn eating<W: World + 'static>() -> Bt<W> {
    Bt::Custom(BehaviorLeaf {
        label: "Eating",
        handler: |ctx| {
            if crate::engine::bt::self_sustain::mid_meal(ctx) {
                crate::engine::bt_nodes::BtResult::Success
            } else {
                crate::engine::bt_nodes::BtResult::Failure
            }
        },
        display_text: None,
    })
}
