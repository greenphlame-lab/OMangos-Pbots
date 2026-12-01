use crate::{Sel, Seq};
/// Holy Priest behavior tree (Classic / Vanilla).
///
/// Priority: Power Word: Shield → Fade (aggro) → PW:Shield on group →
///   Flash Heal (critical) → Greater Heal → Renew → Prayer of Healing (`AoE`) → damage (`offdps`)
///
/// Each heal falls back down its chain (Flash → Greater → Heal → Lesser Heal) so a levelling priest
/// heals with what it knows.
use crate::{
    data::spells::vanilla::priest::{FADE, POWER_WORD_SHIELD, PRAYER_OF_HEALING, RENEW},
    engine::aura_helpers::POWER_WORD_SHIELD_RANKS,
    engine::bt::{
        Bt::{self, CastOnSelf, Cmp, GroupMembersBelow, HealInjuredParty, HealLowest},
        Op::AtLeast,
        Resource::AttackerCount,
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

const WEAKENED_SOUL: SpellId = SpellId(6788);

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (priest-wide list).
        super::boost(),
        // Shield self while a mob is on it (no PW:S, no Weakened Soul). upstream "target of
        // attacker" → "power word: shield" (ACTION_HIGH) — read off the attackers, whatever its
        // health: a healer that only heals is never flagged in combat.
        Seq!(
            Bt::TargetOfAttacker,
            Bt::self_missing_any_rank(POWER_WORD_SHIELD_RANKS),
            Bt::self_missing(WEAKENED_SOUL),
            CastOnSelf(POWER_WORD_SHIELD),
        ),
        // Fade if being attacked.
        Seq!(Cmp(AttackerCount, AtLeast(1)), CastOnSelf(FADE)),
        // Critical heals.
        super::heal_lowest(super::FLASH_HEAL_CHAIN, 0.35),
        super::heal_party(super::FLASH_HEAL_CHAIN, 0.35),
        // Sustained heals.
        super::heal_lowest(super::GREATER_HEAL_CHAIN, 0.55),
        super::heal_party(super::GREATER_HEAL_CHAIN, 0.55),
        // HoT maintenance.
        HealInjuredParty(RENEW, 0.90),
        HealLowest(RENEW, 0.90),
        // Raid AoE heal.
        Seq!(
            GroupMembersBelow(3, 0.70),
            HealInjuredParty(PRAYER_OF_HEALING, 0.70),
        ),
        // Nobody needs a heal: damage (upstream `offdps`).
        super::offdps(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::spells::vanilla::priest::{HEAL, SMITE};
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockUnit, MockWorld};

    const TANK: u64 = 50;
    const MOB: u64 = 60;

    /// In a group the heals keep their priority over the new damage block: a hurt groupmate is
    /// healed, not the mob smitten.
    #[test]
    fn a_grouped_holy_priest_heals_a_hurt_groupmate_before_it_smites() {
        let tree = build_tree::<MockWorld>(ActiveFsm::Combat);
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.health = 100;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.in_combat = true;
        owned.snap.self_.current_target = MOB;
        owned.snap.group_members[0] = TANK;
        owned.snap.group_size = 2;
        owned.interface.with_state(|s| {
            s.can_cast_default = true;
            s.has_los_default = true;
            s.uncastable = [FLASH_HEAL_UNKNOWN, GREATER_HEAL_UNKNOWN]
                .into_iter()
                .collect();
            // Fade was used a moment ago.
            s.spell_cooldown_ms.insert(FADE.raw(), 20_000);
            s.units.insert(
                TANK,
                MockUnit {
                    is_alive: true,
                    health: 20,
                    max_health: 100,
                    ..MockUnit::default()
                },
            );
            s.unit_distance.insert(TANK, 10.0);
            s.units.insert(
                MOB,
                MockUnit {
                    is_alive: true,
                    health: 100,
                    max_health: 100,
                    ..MockUnit::default()
                },
            );
        });
        owned.attackers = vec![MOB];

        let _ = tree.tick(&mut owned.ctx());

        let casts: Vec<_> = owned
            .interface
            .events()
            .into_iter()
            .filter_map(|e| match e {
                MockEvent::CastSpell { spell, target } => Some((spell, target)),
                _ => None,
            })
            .collect();
        assert!(
            casts.contains(&(HEAL, TANK)),
            "the hurt tank is healed down the chain: {casts:?}"
        );
        assert!(!casts.iter().any(|(s, _)| *s == SMITE), "{casts:?}");
    }

    /// `target of attacker`: a mob on the priest gets it shielded at once, at full health — and a
    /// mob on someone else does not.
    #[test]
    fn a_holy_priest_a_mob_turns_on_shields_itself_at_full_health() {
        let shielded = |victim_is_me: bool| {
            let tree = build_tree::<MockWorld>(ActiveFsm::Combat);
            let mut owned = TestCtxOwned::new();
            let me = owned.interface.bot_self();
            owned.snap.self_.is_alive = true;
            owned.snap.self_.health = 100;
            owned.snap.self_.max_health = 100;
            owned.interface.with_state(|s| {
                s.can_cast_default = true;
                s.has_los_default = true;
                s.spell_cooldown_ms.insert(FADE.raw(), 20_000);
                s.units.insert(
                    MOB,
                    MockUnit {
                        is_alive: true,
                        health: 100,
                        max_health: 100,
                        current_target: if victim_is_me { me } else { TANK },
                        ..MockUnit::default()
                    },
                );
            });
            owned.attackers = vec![MOB];
            let _ = tree.tick(&mut owned.ctx());
            owned.interface.events().into_iter().any(|e| {
                matches!(e, MockEvent::CastSpell { spell, target }
                    if spell == POWER_WORD_SHIELD && target == me)
            })
        };
        assert!(shielded(true), "a mob on the priest");
        assert!(!shielded(false), "a mob on the tank");
    }

    const FLASH_HEAL_UNKNOWN: u32 = crate::data::spells::vanilla::priest::FLASH_HEAL.raw();
    const GREATER_HEAL_UNKNOWN: u32 = crate::data::spells::vanilla::priest::GREATER_HEAL.raw();
}
