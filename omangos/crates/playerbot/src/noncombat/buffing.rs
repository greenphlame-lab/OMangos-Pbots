/// Group buffing — apply persistent buffs to party/raid members out of combat.
///
/// Each spec registers the buffs it can apply.  The module scans all group
/// members (and self) and issues a cast for the first member missing a buff.
/// One buff is applied per tick to avoid cast spam.
///
/// Throttled at 5 s so we don't poll every tick.  In combat the subtree
/// returns Failure immediately so it never interrupts the rotation.
use crate::engine::bt_nodes::{BtNode, BtResult, action, cond, seq, throttle};
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// Who can receive this buff.
#[derive(Debug, Clone, Copy)]
pub enum BuffTarget {
    /// Cast on self only.
    Me,
    /// Cast on any group member (including self) missing the aura.
    AnyMember,
    /// Cast specifically on the group's designated tank.
    Tank,
    /// Cast specifically on the group's designated healer.
    Healer,
}

/// One buff the bot knows how to apply.
#[derive(Debug, Clone)]
pub struct GroupBuff {
    /// Spell ID to cast (highest rank — C++ auto-downranks).
    pub spell_id: SpellId,
    /// All ranks of the aura to check. The buff is considered present if ANY
    /// rank is found. This prevents infinite rebuffing when a lower-level bot
    /// applies a lower rank (aura ID differs from the cast spell ID).
    pub aura_ranks: &'static [SpellId],
    /// Who should receive the buff.
    pub target: BuffTarget,
    /// A mana-power-only buff (Arcane Intellect/Brilliance, Divine Spirit, Prayer of Spirit).
    /// upstream `PlayerWithoutAuraPredicate` (`MANGOSBOT_ZERO`): never offered to a non-mana unit —
    /// casting Intellect on a Focus hunter pet or a Rage warrior is wasted and, because the aura
    /// never "sticks" usefully, would re-fire every poll. Default `false`.
    pub mana_only: bool,
}

impl GroupBuff {
    #[must_use]
    pub const fn on_self(spell_id: SpellId, aura_ranks: &'static [SpellId]) -> Self {
        Self {
            spell_id,
            aura_ranks,
            target: BuffTarget::Me,
            mana_only: false,
        }
    }

    #[must_use]
    pub const fn on_party(spell_id: SpellId, aura_ranks: &'static [SpellId]) -> Self {
        Self {
            spell_id,
            aura_ranks,
            target: BuffTarget::AnyMember,
            mana_only: false,
        }
    }

    /// A buff for the group's designated tank only. upstream: `BuffOnTankTrigger`.
    #[must_use]
    pub const fn on_tank(spell_id: SpellId, aura_ranks: &'static [SpellId]) -> Self {
        Self {
            spell_id,
            aura_ranks,
            target: BuffTarget::Tank,
            mana_only: false,
        }
    }

    #[must_use]
    pub const fn on_party_aura(spell_id: SpellId, aura_ranks: &'static [SpellId]) -> Self {
        Self {
            spell_id,
            aura_ranks,
            target: BuffTarget::AnyMember,
            mana_only: false,
        }
    }

    /// Mark this buff as mana-user-only (Intellect/Spirit). Skips non-mana members and pets, per
    /// upstream's `MANGOSBOT_ZERO` predicate. Use on Arcane Intellect/Brilliance, Divine/Prayer of
    /// Spirit.
    #[must_use]
    pub const fn mana_only(mut self) -> Self {
        self.mana_only = true;
        self
    }
}

/// Build a buff subtree for the given buff list.
///
/// Returns Failure when in combat.  Returns Success when a buff cast is issued.
/// Returns Failure (and falls through to follow/idle) when all buffs are present.
#[must_use]
pub fn build_buff_subtree<W: World + 'static>(buffs: Vec<GroupBuff>) -> Box<dyn BtNode<W>> {
    seq(vec![
        // Only buff out of combat.
        cond(|ctx| !ctx.in_combat()),
        throttle(
            5_000,
            action(move |ctx: &mut TickContext<'_, W>| {
                for buff in &buffs {
                    // The highest rank the bot has learned, not the list's top rank (which a
                    // leveling bot's spellbook refuses).
                    let spell = ctx.interface.highest_known_rank(buff.spell_id);
                    if let Some(target_handle) = find_buff_target(ctx, buff)
                        && ctx.interface.cast_spell(spell, target_handle)
                    {
                        ctx.note_spell_cast(spell);
                        return BtResult::Success;
                    }
                }
                BtResult::Failure
            }),
        ),
    ])
}

/// Find the first unit that needs this buff.  Returns None when all eligible
/// targets already have the aura (any rank).
fn find_buff_target<W: World + 'static>(
    ctx: &mut crate::engine::context::TickContext<'_, W>,
    buff: &GroupBuff,
) -> Option<u64> {
    use crate::engine::aura_helpers::has_any_rank;
    use BuffTarget::{AnyMember, Healer, Me, Tank};
    use playerbot_world::UnitHandle;

    let me = ctx.bot_handle;

    match buff.target {
        Me => {
            if has_any_rank(ctx.interface, me, buff.aura_ranks) {
                None
            } else {
                Some(me)
            }
        }

        Tank => ctx
            .interface
            .group_get_tank()
            .filter(|&t| !has_any_rank(ctx.interface, t, buff.aura_ranks)),

        Healer => ctx
            .interface
            .group_get_healer()
            .filter(|&h| !has_any_rank(ctx.interface, h, buff.aura_ranks)),

        AnyMember => {
            // Check self first, then all group members.
            let candidates: Vec<UnitHandle> = std::iter::once(me)
                .chain(
                    ctx.group_members()
                        .iter()
                        .copied()
                        .filter(|&h| h != 0 && h != me),
                )
                .collect();

            candidates
                .into_iter()
                .find(|&h| !has_any_rank(ctx.interface, h, buff.aura_ranks))
        }
    }
}
