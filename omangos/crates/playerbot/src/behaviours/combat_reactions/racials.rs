//! Racial abilities in combat: break a fear or charm (Will of the Forsaken), slip a root or snare
//! (Escape Artist), shed a poison or disease (Stoneform), stun the pack around the bot (War Stomp),
//! burst (Berserking, Blood Fury) and spot stealthers (Perception). Each fires only when its trigger
//! holds, and `UseRacial` only casts a racial the bot knows, so a bot runs exactly its own race's.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/RacialsStrategy.cpp
//! (`RacialsStrategy::InitCombatTriggers`, gated on the `racials` strategy, which `AiFactory` gives
//! every bot) and the triggers it names in `triggers/GenericTriggers.h` (`WOtFTrigger`,
//! `RootedTrigger`, `StoneformTrigger`, `WarStompTrigger`, `BerserkingTrigger` / `BloodFuryTrigger`
//! = `BoostTrigger`, `PerceptionTrigger`). Gift of the Naaru, Mana Tap and Arcane Torrent are
//! post-1.12; Cannibalize is its own behaviour (`maintenance::cannibalize`); Shadowmeld is commented
//! out upstream.
//!
//! Divergences:
//! - `WOtFTrigger::IsActive` returns after its first line, so upstream only ever answers a fear;
//!   Will of the Forsaken also breaks a charm in 1.12, so a charm triggers it here too
//!   (`docs/porting/UPSTREAM_BUGS.md`).
//! - `StoneformTrigger` also fires on a bleed; the bot seam exposes an aura's dispel type but not
//!   its mechanic, so a bleed alone does not trigger Stoneform.
//! - `BoostTrigger`'s "balance" gate (fight only a stronger enemy without a real master) is not
//!   ported, as in every class `boost()` subtree: Berserking and Blood Fury fire whenever missing.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, DispelSchool};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::{Sel, Seq};
use playerbot_world::{SpellId, World};

/// Will of the Forsaken (Undead).
const WILL_OF_THE_FORSAKEN: SpellId = SpellId(7744);
/// Escape Artist (Gnome).
const ESCAPE_ARTIST: SpellId = SpellId(20589);
/// Stoneform (Dwarf).
const STONEFORM: SpellId = SpellId(20594);
/// War Stomp (Tauren).
const WAR_STOMP: SpellId = SpellId(20549);
/// Blood Fury (Orc).
const BLOOD_FURY: SpellId = SpellId(20572);
/// Perception (Human).
const PERCEPTION: SpellId = SpellId(20600);
/// Berserking (Troll) — one id per power type (mana, rage, energy); a troll learns its class's.
const BERSERKING_RANKS: &[SpellId] = &[SpellId(20554), SpellId(26296), SpellId(26297)];

/// `SPELL_AURA_MOD_CHARM`.
const AURA_MOD_CHARM: u32 = 6;
/// `SPELL_AURA_MOD_FEAR`.
const AURA_MOD_FEAR: u32 = 7;
/// `SPELL_AURA_MOD_STEALTH`.
const AURA_MOD_STEALTH: u32 = 16;
/// `SPELL_AURA_MOD_ROOT`.
const AURA_MOD_ROOT: u32 = 26;
/// `SPELL_AURA_MOD_DECREASE_SPEED`.
const AURA_MOD_DECREASE_SPEED: u32 = 33;

/// War Stomp's reach (yards). upstream: `WarStompTrigger`'s `distance <= 8.0f`.
const WAR_STOMP_RANGE: f32 = 8.0;
/// `CLASS_ROGUE` / `CLASS_DRUID` — the stealthers Perception looks for.
const CLASS_ROGUE: u8 = 4;
const CLASS_DRUID: u8 = 11;

/// The `racial_escapes` behaviour: the self-rescue and crowd-breaking racials.
pub(crate) fn escapes<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "racial_escapes",
        // Getting out of a fear, root or poison outranks protecting an ally (910); a party
        // member's dispel (920) and the interrupts above it still come first.
        placements: &[(Tree::CombatReactions, 915)],
        build: |_| {
            Node::new(Sel!(
                Seq!(
                    leaf("feared_or_charmed", feared_or_charmed),
                    use_racial(WILL_OF_THE_FORSAKEN)
                ),
                Seq!(leaf("rooted", rooted), use_racial(ESCAPE_ARTIST)),
                Seq!(
                    leaf("poisoned_or_diseased", poisoned_or_diseased),
                    use_racial(STONEFORM)
                ),
                Seq!(
                    leaf("war_stomp_wanted", war_stomp_wanted),
                    use_racial(WAR_STOMP)
                ),
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::RACIALS))
            .when(Bt::InCombat)
        },
    }
}

/// The `racial_boosts` behaviour: the burst and detection racials.
pub(crate) fn boosts<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "racial_boosts",
        // Low among the reactions — every rescue, interrupt and threat move comes first — but
        // above the combat pipeline, like a class's `boost()` sits above its rotation.
        placements: &[(Tree::CombatReactions, 810)],
        build: |_| {
            Node::new(Sel!(
                berserking(),
                Seq!(Bt::self_missing(BLOOD_FURY), use_racial(BLOOD_FURY)),
                Seq!(
                    leaf("stealther_near", stealther_near),
                    Bt::self_missing(PERCEPTION),
                    use_racial(PERCEPTION),
                ),
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::RACIALS))
            .when(Bt::InCombat)
        },
    }
}

fn use_racial<W: World + 'static>(spell: SpellId) -> Bt<W> {
    Bt::UseRacial(spell)
}

fn leaf<W: World + 'static>(
    label: &'static str,
    handler: fn(&mut TickContext<'_, W>) -> BtResult,
) -> Bt<W> {
    Bt::Custom(BehaviorLeaf {
        label,
        handler,
        display_text: None,
    })
}

/// Berserking, whichever power-type rank the troll knows, when the bot is not already berserk.
fn berserking<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::self_missing_any_rank(BERSERKING_RANKS),
        Bt::Sel(
            BERSERKING_RANKS
                .iter()
                .map(|&rank| use_racial(rank))
                .collect()
        ),
    )
}

fn ok(b: bool) -> BtResult {
    if b {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Whether any aura on the bot applies one of `types` (`SPELL_AURA_*`).
fn self_has_aura_type<W: World + 'static>(ctx: &TickContext<'_, W>, types: &[u32]) -> bool {
    ctx.interface.get_auras(ctx.bot_handle).iter().any(|aura| {
        ctx.interface
            .get_spell_info(aura.spell_id)
            .is_some_and(|spell| {
                spell
                    .effect_apply_aura_name
                    .iter()
                    .any(|kind| types.contains(kind))
            })
    })
}

/// upstream: `WOtFTrigger::IsActive` (`HasAuraType(SPELL_AURA_MOD_FEAR)`), plus the charm its dead
/// second line meant to read.
fn feared_or_charmed<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    ok(self_has_aura_type(ctx, &[AURA_MOD_FEAR, AURA_MOD_CHARM]))
}

/// upstream: `RootedTrigger::IsActive` (`SPELL_AURA_MOD_ROOT` or `SPELL_AURA_MOD_DECREASE_SPEED`)
/// and `CastEscapeArtistAction`'s `!HasAura("stealth")` usefulness gate.
fn rooted<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    ok(
        self_has_aura_type(ctx, &[AURA_MOD_ROOT, AURA_MOD_DECREASE_SPEED])
            && !self_has_aura_type(ctx, &[AURA_MOD_STEALTH]),
    )
}

/// upstream: `StoneformTrigger::IsActive` — a harmful disease or poison on the bot. The dispel scan
/// checks the bot itself first, so a hit on any other member means the bot is clean.
fn poisoned_or_diseased<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let mask = DispelSchool::Disease.mask() | DispelSchool::Poison.mask();
    ok(ctx
        .interface
        .find_dispellable_target(mask)
        .is_some_and(|(unit, _)| unit == ctx.bot_handle))
}

/// upstream: `WarStompTrigger::IsActive` — a current target within 8 yards while the bot is hurt
/// (below `mediumHealth`), surrounded (3+ attackers) or facing an interruptible cast.
fn war_stomp_wanted<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    if ctx.interface.unit_distance(target) > WAR_STOMP_RANGE {
        return BtResult::Failure;
    }
    let hurt =
        crate::num::trunc_f32_u32(ctx.self_hp_pct() * 100.0) < crate::config::get().medium_health;
    ok(hurt || ctx.attackers.len() >= 3 || ctx.interface.is_casting_interruptible(target))
}

/// upstream: `PerceptionTrigger::IsActive` — a rogue or druid among the possible attack targets.
fn stealther_near<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    ok(ctx
        .attackers
        .iter()
        .any(|&unit| matches!(ctx.interface.unit_class(unit), CLASS_ROGUE | CLASS_DRUID)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::BotStateKind;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotAuraInfo, BotSpellInfo, MockEvent, MockWorld, MockWorldBuilder};

    const FEAR_SPELL: u32 = 5782;
    const ROOT_SPELL: u32 = 339;

    fn tree() -> Bt<MockWorld> {
        let kit = Kit::new(PlayerClass::Warrior, PlayerSpec::WarriorArms);
        Sel!(
            (escapes::<MockWorld>().build)(&kit).into_bt(),
            (boosts::<MockWorld>().build)(&kit).into_bt(),
        )
    }

    fn debuff(spell_id: u32) -> BotAuraInfo {
        BotAuraInfo {
            spell_id,
            duration_ms: 5_000,
            max_duration_ms: 5_000,
            stacks: 1,
            is_mine: false,
            is_harmful: true,
            is_passive: false,
        }
    }

    fn aura_spell(id: u32, aura: u32) -> BotSpellInfo {
        BotSpellInfo {
            id,
            is_valid: true,
            effect_apply_aura_name: [aura, 0, 0],
            ..BotSpellInfo::default()
        }
    }

    /// A bot in combat with the `racials` strategy, its world built by `world`.
    fn run(world: MockWorldBuilder) -> Vec<MockEvent> {
        run_world(world.build())
    }

    fn run_world(world: MockWorld) -> Vec<MockEvent> {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true;
        owned.interface = world;
        owned
            .settings
            .strategies
            .get_mut(BotStateKind::Combat)
            .insert(StrategyFlags::RACIALS);
        let mut ctx = owned.ctx();
        let _ = tree().tick(&mut ctx);
        owned.interface.events()
    }

    fn cast_of(events: &[MockEvent], spell: SpellId) -> bool {
        events
            .iter()
            .any(|e| matches!(e, MockEvent::CastSpell { spell: s, .. } if *s == spell))
    }

    #[test]
    fn a_feared_undead_breaks_the_fear() {
        let events = run(MockWorld::builder()
            .knows_spell(WILL_OF_THE_FORSAKEN.raw())
            .aura(1, debuff(FEAR_SPELL))
            .spell_info(FEAR_SPELL, aura_spell(FEAR_SPELL, AURA_MOD_FEAR)));
        assert!(cast_of(&events, WILL_OF_THE_FORSAKEN), "{events:?}");
    }

    /// U112: upstream's trigger only ever answered a fear; a charm is what the racial breaks too.
    #[test]
    fn a_charmed_undead_breaks_the_charm() {
        const MIND_CONTROL: u32 = 605;
        let events = run(MockWorld::builder()
            .knows_spell(WILL_OF_THE_FORSAKEN.raw())
            .aura(1, debuff(MIND_CONTROL))
            .spell_info(MIND_CONTROL, aura_spell(MIND_CONTROL, AURA_MOD_CHARM)));
        assert!(cast_of(&events, WILL_OF_THE_FORSAKEN), "{events:?}");
    }

    #[test]
    fn an_unfeared_undead_keeps_will_of_the_forsaken() {
        let events = run(MockWorld::builder().knows_spell(WILL_OF_THE_FORSAKEN.raw()));
        assert!(!cast_of(&events, WILL_OF_THE_FORSAKEN), "{events:?}");
    }

    #[test]
    fn a_rooted_gnome_escapes() {
        let events = run(MockWorld::builder()
            .knows_spell(ESCAPE_ARTIST.raw())
            .aura(1, debuff(ROOT_SPELL))
            .spell_info(ROOT_SPELL, aura_spell(ROOT_SPELL, AURA_MOD_ROOT)));
        assert!(cast_of(&events, ESCAPE_ARTIST), "{events:?}");
    }

    #[test]
    fn a_poisoned_dwarf_turns_to_stone_but_not_for_a_poisoned_groupmate() {
        let poison = DispelSchool::Poison.mask();
        let events = run_world(
            MockWorld::builder()
                .knows_spell(STONEFORM.raw())
                .build()
                .with_dispellable_target(1, 13_218, poison),
        );
        assert!(cast_of(&events, STONEFORM), "{events:?}");

        let events = run_world(
            MockWorld::builder()
                .knows_spell(STONEFORM.raw())
                .build()
                .with_dispellable_target(7, 13_218, poison),
        );
        assert!(!cast_of(&events, STONEFORM), "{events:?}");
    }

    /// A healthy tauren beside its target, facing `attackers` and no cast: does it stomp?
    fn tauren_stomps(attackers: Vec<u64>) -> bool {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true;
        owned.snap.self_.health = 100;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.current_target = 9;
        owned.attackers = attackers;
        owned.interface = MockWorld::builder()
            .knows_spell(WAR_STOMP.raw())
            .unit_distance(9, 5.0)
            .build();
        owned
            .settings
            .strategies
            .get_mut(BotStateKind::Combat)
            .insert(StrategyFlags::RACIALS);
        let _ = tree().tick(&mut owned.ctx());
        cast_of(&owned.interface.events(), WAR_STOMP)
    }

    #[test]
    fn a_healthy_tauren_stomps_only_when_three_attackers_close_in() {
        assert!(tauren_stomps(vec![9, 10, 11]));
        assert!(!tauren_stomps(vec![9]));
    }

    /// upstream: `CastEscapeArtistAction`'s `!HasAura("stealth")` — a stealthed gnome stays hidden.
    #[test]
    fn a_stealthed_gnome_does_not_break_stealth_to_escape() {
        const STEALTH: u32 = 1784;
        let events = run(MockWorld::builder()
            .knows_spell(ESCAPE_ARTIST.raw())
            .aura(1, debuff(ROOT_SPELL))
            .aura(1, debuff(STEALTH))
            .spell_info(ROOT_SPELL, aura_spell(ROOT_SPELL, AURA_MOD_ROOT))
            .spell_info(STEALTH, aura_spell(STEALTH, AURA_MOD_STEALTH)));
        assert!(!cast_of(&events, ESCAPE_ARTIST), "{events:?}");
    }

    /// `-racials` turns them off: upstream's strategy gate.
    #[test]
    fn without_the_racials_strategy_nothing_fires() {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true;
        owned.interface = MockWorld::builder()
            .knows_spell(WILL_OF_THE_FORSAKEN.raw())
            .knows_spell(BLOOD_FURY.raw())
            .aura(1, debuff(FEAR_SPELL))
            .spell_info(FEAR_SPELL, aura_spell(FEAR_SPELL, AURA_MOD_FEAR))
            .build();
        let _ = tree().tick(&mut owned.ctx());
        let events = owned.interface.events();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MockEvent::CastSpell { .. })),
            "{events:?}"
        );
    }

    #[test]
    fn a_troll_goes_berserk_with_the_rank_it_knows() {
        let events = run(MockWorld::builder().knows_spell(26296));
        assert!(cast_of(&events, SpellId(26296)), "{events:?}");
    }

    #[test]
    fn a_bot_that_knows_no_racial_casts_nothing() {
        let events = run(MockWorld::builder()
            .aura(1, debuff(FEAR_SPELL))
            .spell_info(FEAR_SPELL, aura_spell(FEAR_SPELL, AURA_MOD_FEAR)));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MockEvent::CastSpell { .. })),
            "{events:?}"
        );
    }

    #[test]
    fn the_racials_behaviour_is_mounted_in_every_combat_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Mage,
            PlayerSpec::MageFrost,
        );
        let rendered = format!("{:?}", trees.combat);
        for name in ["racial_escapes", "racial_boosts"] {
            assert!(rendered.contains(name), "{name} is not mounted");
        }
    }
}
