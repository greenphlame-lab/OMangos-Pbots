//! A bot entering a battleground drops Resurrection Sickness, so a bot revived at a Spirit Healer
//! out in the world does not fight the match at a quarter strength. Silvermoon's own rule (S:
//! "bots should lose res sickness when entering bg"); 1.12 keeps the aura across the portal.
//! Self-fails (one aura read) outside a battleground or without the sickness.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// Resurrection Sickness.
const RESURRECTION_SICKNESS: SpellId = SpellId(15007);

/// The `shed_res_sickness_in_bg` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "shed_res_sickness_in_bg",
        placements: &[(Tree::Maintenance, 990)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "ShedResSicknessInBg",
                handler: tick_shed,
                display_text: None,
            }))
            .when(Bt::InBattleground)
            .every(2_000)
        },
    }
}

fn tick_shed<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if !ctx
        .interface
        .has_aura(ctx.bot_handle, RESURRECTION_SICKNESS)
    {
        return BtResult::Failure;
    }
    ctx.interface.remove_aura(RESURRECTION_SICKNESS);
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::MockEvent;

    #[test]
    fn a_sick_bot_drops_the_sickness() {
        let mut owned = TestCtxOwned::new();
        let me = owned.ctx().bot_handle;
        owned.interface.with_state(|s| {
            s.auras
                .entry(me)
                .or_default()
                .push(playerbot_world::BotAuraInfo {
                    spell_id: RESURRECTION_SICKNESS.0,
                    ..Default::default()
                });
        });
        assert_eq!(tick_shed(&mut owned.ctx()), BtResult::Success);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::RemoveAura(s) if *s == RESURRECTION_SICKNESS))
        );
        assert_eq!(tick_shed(&mut TestCtxOwned::new().ctx()), BtResult::Failure);
    }
}
