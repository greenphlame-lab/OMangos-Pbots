use super::*;
use crate::encounters::{EncounterEvent, EncounterFsm};
use crate::engine::blackboard::{Key, Value};

use crate::engine::context::tests::{
    ApplyTestWorld, TestCtxOwned, make_encounter_ctx, make_test_ctx_with,
};

use playerbot_world::{BotLeaveFarAwayFacts, BotRole, MockBot, MockEvent, MockUnit, MockWorld};

#[cfg(feature = "bot-debug")]
#[test]
fn trace_label_names_the_variant_and_keeps_a_number() {
    fn probe(_: &mut TickContext<'_, MockWorld>) -> BtResult {
        BtResult::Success
    }
    const LEAF: BehaviorLeaf<MockWorld> = BehaviorLeaf {
        label: "probe",
        handler: probe,
        display_text: None,
    };

    // A fieldless condition variant renders as its symbol name plus the
    // `#N` discriminant ordinal (the number formerly shown as `Discriminant(N)`).
    let label = Bt::<MockWorld>::IsTank.trace_label();
    let (name, num) = label.split_once('#').expect("label carries a '#'");
    assert_eq!(name, "IsTank ", "expected the variant name, got {label:?}");
    assert!(
        !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()),
        "expected a numeric ordinal after '#', got {label:?}"
    );

    // `Custom` surfaces the meaningful leaf label, not the bare "Custom" variant name —
    // so encounter leaves stay distinguishable instead of collapsing to one discriminant.
    assert!(
        Bt::Custom(LEAF).trace_label().starts_with("probe #"),
        "Custom must use leaf.label"
    );
}

struct MockEncounter {
    active: bool,
}
impl<W: World + 'static> EncounterFsm<W> for MockEncounter {
    fn update(&mut self, _: &EncounterEvent, _: f32, _: u64) {}
    fn phase_id(&self) -> u32 {
        1
    }
    fn is_active(&self) -> bool {
        self.active
    }
    fn is_done(&self) -> bool {
        false
    }
    fn boss_entry(&self) -> u32 {
        1
    }
}

#[test]
fn seq_succeeds_when_all_succeed() {
    use Bt::*;
    let tree = Seq(vec![IsTank, IsTank]);
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::TANK,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
}

#[test]
fn seq_fails_on_first_failure() {
    use Bt::*;
    let tree = Seq(vec![IsTank, IsRanged]);
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::TANK,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn sel_returns_first_success() {
    use Bt::*;
    let tree = Sel(vec![IsRanged, IsTank]);
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::TANK,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
}

#[test]
fn has_debuff_checks_self() {
    let spell = SpellId(12345);
    let tree = Bt::self_has(spell);
    let enc = MockEncounter { active: true };

    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Mage,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Failure);

    let mut iface = MockWorld::new().with_aura(spell);
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Mage,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
}

#[test]
fn class_guard_filters() {
    use Bt::*;
    let tree = Seq(vec![IsClass(PlayerClass::Mage), HoldPosition]);
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new();

    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Mage,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);

    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn cc_type_filter_matches_spell_to_creature() {
    // Polymorph: beasts/humanoids/critters, not undead/demon.
    assert!(cc_spell_targets_type(SpellId(118), 1)); // beast
    assert!(cc_spell_targets_type(SpellId(118), 7)); // humanoid
    assert!(!cc_spell_targets_type(SpellId(118), 6)); // undead
    // Banish: demon/elemental only.
    assert!(cc_spell_targets_type(SpellId(710), 3)); // demon
    assert!(cc_spell_targets_type(SpellId(710), 4)); // elemental
    assert!(!cc_spell_targets_type(SpellId(710), 7)); // humanoid
    // Shackle Undead: undead only.
    assert!(cc_spell_targets_type(SpellId(10955), 6));
    assert!(!cc_spell_targets_type(SpellId(10955), 1));
    // Fear has no creature-type restriction.
    assert!(cc_spell_targets_type(SpellId(5782), 6));
    // Player / unknown type → permissive (can_cast decides).
    assert!(cc_spell_targets_type(SpellId(118), 0));
}

#[test]
fn announce_level_up_dings_only_on_the_flag() {
    let mut iface = MockWorld::new();
    iface.set_human_player_nearby(true);
    let enc = MockEncounter { active: true };

    // Flag set → Ding in /say (when a real human is nearby to hear it).
    let mut owned = TestCtxOwned::new();
    owned.snap.human_player_nearby = true;
    owned.snap.just_leveled = 1;
    owned.snap.self_.level = 20;
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(Bt::AnnounceLevelUp.tick(&mut ctx), BtResult::Success);
    assert!(
        iface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Say { msg, .. } if msg.contains("Ding"))),
        "bot announces the level-up"
    );

    // Flag clear → nothing.
    let mut iface2 = MockWorld::new();
    let mut owned2 = TestCtxOwned::new();
    owned2.snap.just_leveled = 0;
    let mut ctx2 = make_encounter_ctx(
        &mut owned2,
        &mut iface2,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(Bt::AnnounceLevelUp.tick(&mut ctx2), BtResult::Failure);
    assert!(iface2.events().is_empty());
}

#[test]
fn quest_turn_in_says_a_reaction() {
    let mut iface = MockWorld::new();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.snap.human_player_nearby = true;
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    say_quest_done(&mut ctx, 42);
    assert!(
        iface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Say { msg, .. } if !msg.is_empty())),
        "bot reacts in /say when it hands in a quest"
    );
}

#[test]
fn in_instance_reads_snapshot() {
    let mut iface = MockWorld::new();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Rogue,
        BotRole::DPS,
    );
    assert_eq!(Bt::InInstance.tick(&mut ctx), BtResult::Failure);

    let mut owned2 = TestCtxOwned::new();
    owned2.snap.instance_id = 1; // inside a dungeon/raid
    let mut ctx2 = make_encounter_ctx(
        &mut owned2,
        &mut iface,
        &enc,
        PlayerClass::Rogue,
        BotRole::DPS,
    );
    assert_eq!(Bt::InInstance.tick(&mut ctx2), BtResult::Success);
}

#[test]
fn hunter_interrupt_is_silencing_shot() {
    // Hunters' only interrupt (wotlk MM talent). can_cast gates it to those
    // who actually know it, so listing it unconditionally is safe.
    assert_eq!(
        class_interrupt_spells(PlayerClass::Hunter),
        &[SILENCING_SHOT]
    );
    // Warlock still has no *personal* interrupt (pet Spell Lock handles it).
    assert!(class_interrupt_spells(PlayerClass::Warlock).is_empty());
}

#[test]
fn warlock_pet_spell_locks_interruptible_target() {
    // A warlock has no personal interrupt; its Felhunter Spell Locks the
    // enemy caster instead.
    let tree = Bt::Interrupt;
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new()
        .with_interruptible_target()
        .with_living_pet();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 100;
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warlock,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
    assert!(
        iface.events().iter().any(|e| matches!(
            e,
            MockEvent::CastPetSpell { spell, .. } if *spell == SPELL_LOCK_R2
        )),
        "Felhunter casts Spell Lock on the enemy caster"
    );
}

#[test]
fn ammo_restock_plan_tops_up_low_hunter() {
    // Level-40 bow hunter holding 1 stack (≤ low threshold) → buy up to
    // max (5 + 40/10 = 9 stacks), i.e. 8 missing stacks × 200.
    let mut iface = MockWorld::builder()
        .equipped_ranged_subclass(2) // bow
        .current_ammo_id(2512)
        .item_in_bags(2512, 200)
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 3; // hunter
    owned.snap.self_.level = 40;
    let ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Hunter,
        BotRole::DPS,
    );
    assert_eq!(
        ammo_restock_plan(&ctx),
        Some(crate::factory::ammo::RestockPlan {
            entry: 2512,
            quantity: 8 * 200,
            // Arrows load into `PLAYER_AMMO_ID`; a thrown weapon would not.
            load_as_ammo: true,
        })
    );
}

/// A hunter with a bow and arrows stays at range; with the quiver empty it fights in melee, since
/// every shot is refused without ammo.
#[test]
fn a_hunter_out_of_ammo_fights_in_melee() {
    for (arrows, ranged) in [(200, true), (0, false)] {
        let mut builder = MockWorld::builder()
            .equipped_ranged_subclass(2) // bow
            .current_ammo_id(2512);
        if arrows > 0 {
            builder = builder.item_in_bags(2512, arrows);
        }
        let mut iface = builder.build();
        let enc = MockEncounter { active: true };
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.class_id = 3; // hunter
        owned.snap.self_.level = 30;
        let ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &enc,
            PlayerClass::Hunter,
            BotRole::DPS,
        );
        assert_eq!(ctx.is_ranged_or_healer(), ranged, "{arrows} arrows");
    }
}

/// S's Nongu, Dec 6: a hunter whose gun is broken cannot shoot (every shot "not castable"), so it
/// fights in melee like one out of ammo instead of standing at range doing nothing.
#[test]
fn a_hunter_with_a_broken_gun_fights_in_melee() {
    for (broken, ranged) in [(false, true), (true, false)] {
        let mut iface = MockWorld::builder()
            .equipped_ranged_subclass(3) // gun
            .current_ammo_id(3033)
            .item_in_bags(3033, 600)
            .ranged_weapon_broken(broken)
            .build();
        let enc = MockEncounter { active: true };
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.class_id = 3; // hunter
        owned.snap.self_.level = 44;
        let ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &enc,
            PlayerClass::Hunter,
            BotRole::DPS,
        );
        assert_eq!(ctx.is_ranged_or_healer(), ranged, "broken gun: {broken}");
    }
}

/// A warrior with a bow and arrows opening a fight of its own on a mob out of reach shoots it and
/// lets it come (a pull record), once: the next engage on the same mob is a melee swing. A mob in
/// reach, or a warrior with no arrows, is a plain melee engage.
#[test]
fn a_wild_warrior_with_a_bow_opens_with_a_shot() {
    const MOB: UnitHandle = 0x500;
    let world = |arrows: u32, distance: f32| {
        let mut builder = MockWorld::builder()
            .equipped_weapon_subclass(2, 2) // ranged slot: a bow
            .equipped_ranged_subclass(2)
            .current_ammo_id(2512)
            .knows_spell(crate::data::spells::vanilla::ranged::SHOOT_BOW.0)
            .unit(
                MOB,
                MockUnit {
                    is_alive: true,
                    level: 10,
                    ..MockUnit::default()
                },
            )
            .unit_distance(MOB, distance);
        if arrows > 0 {
            builder = builder.item_in_bags(2512, arrows);
        }
        builder.build()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 1; // warrior
    owned.interface = world(400, 25.0);
    let mut ctx = owned.ctx();
    assert!(ctx.can_shoot_pull());
    assert!(ctx.engage(MOB));
    assert_eq!(
        ctx.blackboard.pull.map(|p| p.target),
        Some(MOB),
        "shoots first"
    );
    assert!(
        !ctx.interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(_))),
        "no melee swing on a shot pull"
    );

    // The same mob again (the shot never landed): melee.
    ctx.blackboard.pull = None;
    assert!(ctx.engage(MOB));
    assert!(ctx.blackboard.pull.is_none(), "one shot pull a mob");

    for (arrows, distance) in [(0, 25.0), (400, 6.0)] {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.class_id = 1;
        owned.interface = world(arrows, distance);
        let mut ctx = owned.ctx();
        assert!(ctx.engage(MOB));
        assert!(
            ctx.blackboard.pull.is_none(),
            "{arrows} arrows at {distance} yards: a melee engage"
        );
    }
}

/// S, Dec 6: ammo "should be in their prio to get if they dont have it ... after they can afford
/// repair". An out-of-ammo hunter makes the trip only with money left over the repair bill; with
/// a stack still in the bags, or after a visit found no vendor selling it, it does not.
#[test]
fn an_ammo_trip_waits_for_the_repair_money() {
    let world = |arrows: u32, money: u32, bill: u32| {
        let mut builder = MockWorld::builder()
            .equipped_ranged_subclass(2)
            .current_ammo_id(2512)
            .money(money);
        if arrows > 0 {
            builder = builder.item_in_bags(2512, arrows);
        }
        let mut world = builder.build();
        world.with_state(|s| s.repair_bill = bill);
        world
    };
    let board = crate::engine::blackboard::Blackboard::default();
    let due = |w: &MockWorld, b: &crate::engine::blackboard::Blackboard| {
        super::ammo_trip_due(w, b, 3, 30, 1_000)
    };
    assert!(
        due(&world(0, 5_000, 1_000), &board),
        "out, and money past the bill"
    );
    assert!(
        !due(&world(0, 900, 1_000), &board),
        "the repair comes first"
    );
    assert!(!due(&world(250, 5_000, 0), &board), "a stack left");
    let mut futile = crate::engine::blackboard::Blackboard::default();
    futile.set(Key::AmmoFutileUntilMs, Value::U64(5_000));
    assert!(
        !due(&world(0, 5_000, 0), &futile),
        "no vendor sold it last visit"
    );
}

/// The ammo buy asks for lots (200 rounds each), as many as the money past the repair pays for:
/// asking for the rounds asked for up to 255 lots, which the server refused for want of money.
#[test]
fn ammo_is_bought_by_the_lot() {
    use super::town::ammo_lots;
    assert_eq!(
        ammo_lots(1_600, 200, 50, 10),
        5,
        "eight wanted, five paid for"
    );
    assert_eq!(ammo_lots(1_600, 200, 5_000, 10), 8, "all eight");
    assert_eq!(ammo_lots(150, 200, 5_000, 10), 1, "part of a lot is a lot");
}

#[test]
fn ammo_restock_plan_skips_when_stocked() {
    let mut iface = MockWorld::builder()
        .equipped_ranged_subclass(2)
        .current_ammo_id(2512)
        .item_in_bags(2512, 1000) // 5 stacks > low threshold
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 3;
    owned.snap.self_.level = 40;
    let ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Hunter,
        BotRole::DPS,
    );
    assert_eq!(ammo_restock_plan(&ctx), None);
}

#[test]
fn ammo_restock_plan_skips_non_ammo_class() {
    let mut iface = MockWorld::builder()
        .equipped_ranged_subclass(2)
        .current_ammo_id(2512)
        .item_in_bags(2512, 200)
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 8; // mage — never uses ammo
    owned.snap.self_.level = 40;
    let ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Mage,
        BotRole::DPS,
    );
    assert_eq!(ammo_restock_plan(&ctx), None);
}

#[test]
fn warlock_without_pet_cannot_interrupt() {
    // No pet → no interrupt available (warlocks have no personal one).
    let tree = Bt::Interrupt;
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new().with_interruptible_target();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 100;
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warlock,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn not_inverts() {
    use Bt::*;
    let tree = IsTank.not();
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Mage,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
}

#[test]
fn move_away_from_raid_with_safe_pos() {
    use Bt::*;
    let tree = MoveAwayFromRaid(40.0);
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::new().with_safe_pos();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Running);
}

#[test]
fn flee_commits_to_one_destination_instead_of_thrashing() {
    // Regression: a surrounded bot's flee solver returns a different "max distance from the pack"
    // point every tick; un-throttled, each re-issue restarts the escape spline and the bot
    // oscillates ~0.5yd in place and dies. `move_to_safe` must COMMIT to a destination and keep
    // running to it within the window, ignoring the flip-flopping solver.
    use crate::engine::blackboard::Key;
    use playerbot_world::BotPosition;
    let pt = |x: f32| BotPosition {
        x,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let last_move = |iface: &MockWorld| {
        iface.events().iter().rev().find_map(|e| match e {
            MockEvent::MoveTo { x, y, z } => Some((*x, *y, *z)),
            _ => None,
        })
    };

    let mut owned = TestCtxOwned::new();
    owned.time_ms = 10_000;
    // First flee solution: point A, far from the bot (at the origin) so it isn't "reached".
    owned.interface.set_safe_pos(Some(pt(100.0)));
    assert_eq!(
        Bt::FleeToSafe(20.0).tick(&mut owned.ctx()),
        BtResult::Running
    );
    assert_eq!(
        owned.blackboard.get_vec3(Key::LastSafePosition),
        Some((100.0, 0.0, 0.0)),
        "first tick commits to A"
    );
    assert_eq!(last_move(&owned.interface), Some((100.0, 0.0, 0.0)));

    // Solver now flips to the OPPOSITE point B. Within the commit window the bot must keep
    // running to A, not thrash toward B.
    owned.interface.set_safe_pos(Some(pt(-100.0)));
    assert_eq!(
        Bt::FleeToSafe(20.0).tick(&mut owned.ctx()),
        BtResult::Running
    );
    assert_eq!(
        last_move(&owned.interface),
        Some((100.0, 0.0, 0.0)),
        "within the commit window the bot stays committed to A (no thrash to B)"
    );

    // Once the commit window elapses, it re-solves and commits to the new best point B.
    owned.time_ms += 2_000;
    assert_eq!(
        Bt::FleeToSafe(20.0).tick(&mut owned.ctx()),
        BtResult::Running
    );
    assert_eq!(
        owned.blackboard.get_vec3(Key::LastSafePosition),
        Some((-100.0, 0.0, 0.0)),
        "after the window it re-solves to B"
    );
    assert_eq!(last_move(&owned.interface), Some((-100.0, 0.0, 0.0)));
}

#[test]
fn attack_nearest_succeeds_with_targets() {
    use Bt::*;
    let tree = AttackNearest;
    let enc = MockEncounter { active: true };
    // The attacker must also be a valid target (`can_attack`) — the mock reads its hostiles.
    let mut iface = MockWorld::builder().nearby_hostile(vec![42]).build();
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![42];
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(tree.tick(&mut ctx), BtResult::Success);
}

/// The attacker set remembers a recent hit, so a mob that clawed the bot and was then sheeped
/// is still in it: `AttackNearest` must pass over it to the next attacker, not break the CC.
#[test]
fn attack_nearest_passes_over_a_crowd_controlled_attacker() {
    const SHEEPED: UnitHandle = 42;
    const OTHER: UnitHandle = 43;
    let enc = MockEncounter { active: true };
    let mut iface = MockWorld::builder()
        .attackers(vec![SHEEPED, OTHER])
        .unit_distance(SHEEPED, 2.0)
        .unit_distance(OTHER, 8.0)
        .unattackable(SHEEPED)
        .build();
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![SHEEPED, OTHER];
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );

    assert_eq!(Bt::AttackNearest.tick(&mut ctx), BtResult::Success);
    assert!(iface.events().contains(&MockEvent::Attack(OTHER)));
    assert!(!iface.events().contains(&MockEvent::Attack(SHEEPED)));
}

#[test]
fn attack_least_hp_fails_without_attackers() {
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![];
    assert_eq!(Bt::AttackLeastHp.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn debuff_off_target_attacker_fails_with_no_attackers() {
    // Nothing to spread the debuff to.
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![];
    assert_eq!(
        Bt::DebuffOffTargetAttacker(SpellId(1), &[]).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn use_mana_gem_fails_with_no_gem_in_bags() {
    // Default mock carries no items → nothing to use.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::UseManaGem.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn conjure_mana_gem_fails_when_no_rank_known() {
    // Default mock knows no conjure rank and carries no gem → can't conjure.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::ConjureManaGem.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn can_fight_elite_is_false_when_solo() {
    // A solo bot (default group size 0) is never cleared for elites, so grind skips them.
    let mut owned = TestCtxOwned::new();
    assert!(!super::can_fight_elite(&owned.ctx()));
}

#[test]
fn cannibalize_fails_when_not_known() {
    // Default mock knows no spell → a non-Forsaken bot never tries Cannibalize.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::Cannibalize.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn rebind_home_at_inn_fails_when_not_at_an_inn() {
    // Default mock has no innkeeper in reach → the seam declines, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::RebindHomeAtInn.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn grind_mob_underfoot_fails_with_nothing_nearby() {
    // No nearby mobs → the condition Fails, so the opportunistic-grind branch is transparent and
    // a travelling bot keeps travelling. This is the invariant that keeps grind-before-travel from
    // trapping a bot that has no mob in its path.
    let mut owned = TestCtxOwned::new();
    assert!(owned.nearby.is_empty());
    assert_eq!(
        Bt::GrindMobUnderfoot.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn activate_area_trigger_fails_when_in_no_trigger() {
    // Default mock reports no area trigger underfoot → the seam declines, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::ActivateAreaTrigger.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn reveal_gathering_node_fails_when_solo_or_no_node() {
    // Default mock: ungrouped with no node in sight → the seam declines, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::RevealGatheringNode.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn clear_needless_war_fails_when_nothing_at_war() {
    // Default mock has no needless at-war factions → the seam declines, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::ClearNeedlessWar.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn nowar_strategy_is_off_by_default() {
    // Upstream `NoWarStrategy` is a toggle strategy, never in the default set, so the
    // maintenance `ClearNeedlessWar` branch is gated off until a master/config enables `nowar`.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::StrategyEnabled(StrategyFlags::NOWAR).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn nowar_strategy_gate_opens_when_enabled() {
    use crate::bot::settings::BotStateKind;
    // Enabling the `nowar` strategy in the non-combat slot opens the gate.
    let mut owned = TestCtxOwned::new();
    owned
        .settings
        .strategies
        .set(BotStateKind::NonCombat, StrategyFlags::NOWAR);
    assert_eq!(
        Bt::StrategyEnabled(StrategyFlags::NOWAR).tick(&mut owned.ctx()),
        BtResult::Success
    );
}

#[test]
fn move_out_of_collision_fails_when_not_crowded() {
    // Default mock has no nearby friendly units → not crowded, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::MoveOutOfCollision.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn jump_fails_when_standing_still() {
    // Default mock reports the bot not moving → no bunny-hop, so the leaf Fails.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::Jump.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn flees_a_much_higher_level_attacker_even_at_full_health() {
    use crate::bot::settings::BotStateKind;
    // Arrange — a level-1 bot at full HP, attacked by one level-15 mob at full HP.
    let mut owned = TestCtxOwned::new();
    owned
        .settings
        .strategies
        .set(BotStateKind::Combat, StrategyFlags::FLEE);
    owned.snap.self_.level = 1;
    owned.snap.self_.health = 45;
    owned.snap.self_.max_health = 45;
    owned.snap.self_.max_mana = 0;
    owned.attackers = vec![42];
    owned.interface = MockWorld::builder()
        .unit(
            42,
            MockUnit {
                level: 15,
                health: 100,
                max_health: 100,
                ..Default::default()
            },
        )
        .build();

    // Act / Assert — outnumbered on level-scaled power (foe ~2800 vs friend ~200), so flee
    // even at full HP rather than suicide on the higher-level mob.
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
}

#[test]
fn no_bot_flees_with_fleeing_disabled() {
    // `AiPlayerbot.FleeingEnabled = 0`: the flee movement refuses outright.
    let mut cfg = crate::config::BotConfigToml::default().into_flat();
    cfg.fleeing_enabled = false;
    crate::config::install(cfg);
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![42];
    // A safe spot to run to exists — only the knob stops the bot.
    owned.interface = MockWorld::new().with_safe_pos();
    assert_eq!(Bt::FleeFromCombat.tick(&mut owned.ctx()), BtResult::Failure);
    assert!(
        !owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::MoveTo { .. })),
        "no flee move is issued"
    );
}

#[test]
fn holds_against_an_even_level_attacker_at_full_health() {
    use crate::bot::settings::BotStateKind;
    // Arrange — a level-10 bot at full HP vs a single level-10 mob at full HP.
    let mut owned = TestCtxOwned::new();
    owned
        .settings
        .strategies
        .set(BotStateKind::Combat, StrategyFlags::FLEE);
    owned.snap.self_.level = 10;
    owned.snap.self_.health = 100;
    owned.snap.self_.max_health = 100;
    owned.attackers = vec![42];
    owned.interface = MockWorld::builder()
        .unit(
            42,
            MockUnit {
                level: 10,
                health: 100,
                max_health: 100,
                ..Default::default()
            },
        )
        .build();

    // Act / Assert — an even fight at full HP (foe ~100 < friend ~200): stand and fight.
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

/// A caster whose targeting arm only names its mob for the tick (the policy focus, a quest mob)
/// still ends the engage with that mob SELECTED — its target between ticks — and never swings at
/// it from range. The live capture: a priest fighting a Defias Rogue Wizard read `tgt=0` for the
/// whole fight. upstream: `AttackAction::Attack` (`SetSelectionGuid`).
#[test]
fn a_casters_engage_selects_its_focus() {
    const MOB: playerbot_world::UnitHandle = 77;
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .unit(
            MOB,
            MockUnit {
                is_alive: true,
                level: 10,
                health: 100,
                max_health: 100,
                ..Default::default()
            },
        )
        .unit_distance(MOB, 25.0)
        .build();
    owned.interface.with_state(|s| {
        s.nearby_hostile = vec![MOB];
    });
    owned.settings.focus_target = Some(MOB);
    {
        let mut ctx = owned.ctx();
        ctx.class = crate::bot::state::PlayerClass::Mage;
        let engage = Bt::<MockWorld>::Seq(vec![Bt::FocusAttack, Bt::EngageTarget]);
        assert_eq!(engage.tick(&mut ctx), BtResult::Success);
    }
    let events = owned.interface.events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, MockEvent::SelectTarget(t) if *t == MOB)),
        "the focus is selected: {events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, MockEvent::Attack(_))),
        "a caster at 25 yards does not swing: {events:?}"
    );
}

/// A caster out of mana wands rather than standing at range swinging at nothing (Silvermoon:
/// "caster bots never wand when OOM, they just stand there"); only a wandless one melees.
#[test]
fn an_out_of_mana_caster_wands_and_only_a_wandless_one_melees() {
    const MOB: playerbot_world::UnitHandle = 77;
    let run = |wand: bool| {
        let mut owned = TestCtxOwned::new();
        let mut builder = MockWorld::builder()
            .self_snap(MockUnit {
                is_alive: true,
                in_combat: true,
                mana: 20,
                max_mana: 1000,
                ..Default::default()
            })
            .unit(
                MOB,
                MockUnit {
                    is_alive: true,
                    in_combat: true,
                    level: 10,
                    health: 100,
                    max_health: 100,
                    ..Default::default()
                },
            )
            .unit_distance(MOB, 25.0);
        if wand {
            builder = builder.equipped_weapon_subclass(2, 19);
        }
        owned.interface = builder.build();
        owned.interface.with_state(|s| {
            s.nearby_hostile = vec![MOB];
        });
        owned.snap.self_.in_combat = true;
        owned.snap.self_.mana = 20;
        owned.snap.self_.max_mana = 1000;
        owned.settings.focus_target = Some(MOB);
        {
            let mut ctx = owned.ctx();
            ctx.class = crate::bot::state::PlayerClass::Mage;
            let engage = Bt::<MockWorld>::Seq(vec![Bt::FocusAttack, Bt::EngageTarget]);
            assert_eq!(engage.tick(&mut ctx), BtResult::Success);
        }
        owned.interface.events()
    };
    let events = run(true);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, MockEvent::AutoShoot(t) if *t == MOB)),
        "an OOM caster with a wand shoots it: {events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, MockEvent::Attack(_))),
        "it does not melee: {events:?}"
    );
    let events = run(false);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(t) if *t == MOB)),
        "a wandless OOM caster melees: {events:?}"
    );
}

#[test]
fn broken_gear_still_runs_back_for_the_body() {
    // Silvermoon: gear at 0% is no reason for the healer — its durability loss and sickness kept
    // broke bots dying on the walk to town. With a corpse to run to, a fresh death corpse-runs.
    use crate::engine::blackboard::{Key, Value};
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 0;
    owned.time_ms = 60_000;
    owned
        .blackboard
        .set(Key::DeathTimestampMs, Value::U64(60_000));
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Failure);
}

/// A player's own character the bot AI plays for them never takes the spirit healer on its own,
/// even with broken gear (Silvermoon: S's Chino was revived at the healer half a second after
/// dying, then again halfway back to its body).
#[test]
fn an_owned_character_never_spirit_heals_on_its_own() {
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    mock.owned_character = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 0;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Failure);
}

/// A dead bot with intact gear, a corpse to run to, and a fresh death corpse-runs rather than
/// spirit-heals — the baseline where none of the gates trip.
#[test]
fn corpse_run_when_freshly_dead_with_good_gear() {
    use crate::engine::blackboard::{Key, Value};
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100;
    owned.time_ms = 60_000;
    owned
        .blackboard
        .set(Key::DeathTimestampMs, Value::U64(60_000));
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Failure);
}

/// Dead longer than 20 minutes → give up the corpse run and revive at the healer, even with
/// intact gear and a single death. upstream: `deadTime > 20 * MINUTE`.
#[test]
fn spirit_heal_after_twenty_minutes_dead() {
    use crate::engine::blackboard::{Key, Value};
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100;
    owned.time_ms = 21 * 60 * 1000;
    owned.blackboard.set(Key::DeathTimestampMs, Value::U64(0));
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Success);
}

/// No corpse to run back to → revive at the healer (the abnormal-case safety net).
#[test]
fn spirit_heal_when_there_is_no_corpse() {
    let mut mock = BtTestWorld::new();
    mock.corpse_present = false;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Success);
}

/// Enemies camp the corpse (corpse in sight, grave far) → revive at the graveyard instead of
/// running back into them. upstream: `enemiesNear && corpseInSight → true`.
#[test]
fn spirit_heal_when_enemies_camp_the_corpse() {
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true; // corpse reported at the origin
    mock.graveyard_pos = Some(playerbot_world::BotPosition {
        x: 1000.0,
        y: 1000.0,
        ..Default::default()
    });
    mock.nearby_hostiles = vec![7]; // a hostile in range
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100; // bot at the origin → corpse in sight, grave far
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Success);
}

/// A dead bot grouped with a real-player master normally WAITS for its master to rez it (Failure)
/// rather than running to a healer — the wait-for-master courtesy, while freshly dead.
#[test]
fn mastered_bot_waits_for_master_before_giveup() {
    use crate::engine::blackboard::{Key, Value};
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    mock.has_real_player_master = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100; // gear fine — no voluntary spirit-heal reason
    owned.time_ms = 100_000;
    owned
        .blackboard
        .set(Key::DeathTimestampMs, Value::U64(90_000)); // dead 10s, well inside the give-up
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Failure);
}

/// But once it has been stuck dead past the corpse-run give-up window, a mastered bot self-rescues
/// at the spirit healer ANYWAY — the master isn't coming, and lying dead for minutes breaks the
/// illusion. This is the stranding fix (a bot grouped with a player who never rez'd it waited
/// forever until the group broke).
#[test]
fn mastered_bot_self_rescues_after_corpse_run_giveup() {
    use crate::engine::blackboard::{Key, Value};
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    mock.has_real_player_master = true;
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100;
    owned.time_ms = 500_000;
    owned
        .blackboard
        .set(Key::DeathTimestampMs, Value::U64(100_000)); // dead 400s > the 6-minute give-up
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Success);
}

/// Enemies near the graveyard (grave in sight) → run for the corpse rather than res into them.
/// upstream: `enemiesNear && graveInSight → false`.
#[test]
fn corpse_run_when_enemies_camp_the_graveyard() {
    let mut mock = BtTestWorld::new();
    mock.corpse_present = true;
    mock.graveyard_pos = Some(playerbot_world::BotPosition::default()); // grave at origin = in sight
    mock.nearby_hostiles = vec![7];
    let mut owned = TestCtxOwned::new();
    owned.snap.durability_pct = 100;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::ShouldSpiritHealer.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn protect_low_ally_fails_when_bop_not_known() {
    // Default mock knows no spell → a non-paladin / un-learned bot never tries BoP.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::ProtectLowAlly.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn fear_ward_party_fails_when_not_known() {
    // Default mock knows no spell → a non-dwarf priest never tries Fear Ward.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::FearWardParty.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn fear_ward_incoming_fails_when_not_known() {
    // A non-dwarf priest never reacts to a fear cast.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::FearWardIncoming.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn fear_ward_incoming_fails_when_no_fear_is_being_cast() {
    // Knows Fear Ward, but nothing is fear-casting → the reactive stays transparent.
    use crate::data::spells::vanilla::priest::FEAR_WARD;
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder().knows_spell(FEAR_WARD.raw()).build();
    assert_eq!(
        Bt::FearWardIncoming.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn free_rooted_ally_fails_for_a_non_paladin() {
    // Default ctx is a warrior — only paladins free roots.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::FreeRootedAlly.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn free_rooted_ally_fails_when_nobody_is_rooted() {
    // A paladin who knows Blessing of Freedom, but the mock reports nobody rooted.
    use crate::data::spells::vanilla::paladin::BLESSING_OF_FREEDOM;
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .knows_spell(BLESSING_OF_FREEDOM.raw())
        .build();
    let mut ctx = owned.ctx();
    ctx.class = PlayerClass::Paladin;
    assert_eq!(Bt::FreeRootedAlly.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn free_rooted_ally_frees_a_rooted_member() {
    // A paladin who knows Blessing of Freedom and the mock reports a rooted ally.
    use crate::data::spells::vanilla::paladin::BLESSING_OF_FREEDOM;
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .knows_spell(BLESSING_OF_FREEDOM.raw())
        .build()
        .with_rooted_party_member(0x800);
    let mut ctx = owned.ctx();
    ctx.class = PlayerClass::Paladin;
    assert_eq!(Bt::FreeRootedAlly.tick(&mut ctx), BtResult::Success);
}

#[test]
fn give_conjured_fails_with_no_conjured_food() {
    // Default mock carries nothing → nothing to share.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::GiveConjured(true).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn conjure_for_party_fails_for_a_non_mage() {
    // Default ctx is a warrior — only mages conjure.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::ConjureForParty(true).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn conjure_for_party_fails_when_nobody_needs_food() {
    // A mage, but the mock reports no party member lacking food → nothing to conjure for.
    let mut owned = TestCtxOwned::new();
    let mut ctx = owned.ctx();
    ctx.class = PlayerClass::Mage;
    assert_eq!(Bt::ConjureForParty(true).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn create_soulstone_fails_when_no_rank_known() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::CreateSoulstone.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn soulstone_ally_fails_with_no_soulstone_carried() {
    // No soulstone item in bags → nothing to hand out.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::SoulstoneAlly.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn move_out_of_contact_fails_without_target() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::MoveOutOfContact.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn aoe_cluster_count_counts_only_the_densest_clump() {
    use playerbot_world::{BotPosition, MockUnit};
    let at = |x: f32| MockUnit {
        pos: BotPosition {
            x,
            y: 0.0,
            z: 0.0,
            o: 0.0,
            map_id: 0,
        },
        ..Default::default()
    };
    // Two attackers within the 10y (aoe_radius*2) window, one far away.
    let mut iface = MockWorld::builder()
        .unit(40, at(0.0))
        .unit(41, at(5.0))
        .unit(42, at(100.0))
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![40, 41, 42];
    let (two, three) = {
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &enc,
            PlayerClass::Mage,
            BotRole::DPS,
        );
        // The clump is the two close attackers; the lone far one never reaches 3.
        (
            Bt::Cmp(Resource::AoeClusterCount, Op::AtLeast(2)).tick(&mut ctx),
            Bt::Cmp(Resource::AoeClusterCount, Op::AtLeast(3)).tick(&mut ctx),
        )
    };
    assert_eq!(two, BtResult::Success, "two attackers are clustered");
    assert_eq!(three, BtResult::Failure, "but not three");
}

#[test]
fn interrupt_enemy_healer_fails_with_no_casting_enemy_nearby() {
    // Default ctx is a Warrior (has Pummel/Shield Bash) with no nearby units → nothing to
    // interrupt, so the leaf fails cleanly.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::InterruptEnemyHealer.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

/// The weakest attacker under a crowd control is passed over — DPS never breaks the sheep.
#[test]
fn attack_least_hp_passes_over_a_crowd_controlled_attacker() {
    let wounded = |health| MockUnit {
        health,
        max_health: 1000,
        ..Default::default()
    };
    let mut iface = MockWorld::builder()
        .unit(40, wounded(500))
        .unit(41, wounded(100))
        .attackers(vec![40, 41])
        .unattackable(41)
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![40, 41];
    let mut ctx = make_encounter_ctx(
        &mut owned,
        &mut iface,
        &enc,
        PlayerClass::Warrior,
        BotRole::DPS,
    );
    assert_eq!(Bt::AttackLeastHp.tick(&mut ctx), BtResult::Success);
    assert!(iface.events().contains(&MockEvent::Attack(40)));
    assert!(!iface.events().contains(&MockEvent::Attack(41)));
}

#[test]
fn attack_least_hp_picks_the_lowest_health_attacker() {
    use playerbot_world::MockUnit;
    let mut iface = MockWorld::builder()
        .unit(
            40,
            MockUnit {
                health: 500,
                max_health: 1000,
                ..Default::default()
            },
        )
        .unit(
            41,
            MockUnit {
                health: 100,
                max_health: 1000,
                ..Default::default()
            },
        )
        .attackers(vec![40, 41])
        .build();
    let enc = MockEncounter { active: true };
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![40, 41];
    let result = {
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &enc,
            PlayerClass::Warrior,
            BotRole::DPS,
        );
        Bt::AttackLeastHp.tick(&mut ctx)
    };
    assert_eq!(result, BtResult::Success);
    let attacked = iface.events().into_iter().rev().find_map(|e| match e {
        MockEvent::Attack(t) => Some(t),
        _ => None,
    });
    assert_eq!(
        attacked,
        Some(41),
        "should focus the 100-HP attacker, not the 500-HP one"
    );
}

#[test]
fn throttle_blocks_rapid_ticks() {
    let tree = Bt::throttle(5_000, Bt::AttackNearest);
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder().nearby_hostile(vec![42]).build();
    owned.attackers = vec![42];
    owned.time_ms = 10_000;

    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);

    // Second tick within throttle window → Failure.
    owned.time_ms = 12_000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);

    // After throttle window → Success again.
    owned.time_ms = 16_000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
}

#[test]
fn consumables_recovery() {
    use Bt::*;
    // Low HP, out of combat → Running (recovering). The bot must actually
    // carry food: `tick_consumables` now falls through when there is nothing
    // to consume (the "sits pretending to eat with an empty bag" fix), so
    // seed a food item id in the mock's bags.
    let tree = Seq(vec![InCombat.not(), Consumables]);
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder().food_drink_in_bags(4540).build(); // Tough Hunk of Bread
    owned.snap.self_.health = 500;
    owned.snap.self_.max_health = 1000;
    owned.snap.self_.mana = 1000;
    owned.snap.self_.max_mana = 1000;
    owned.snap.self_.power_type = 0;
    owned.snap.self_.in_combat = false;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Running);

    // Reaching full WHILE recovering → Success (recovery just completed). The
    // hysteresis keeps the "recovering" marker live ~2s, so the first tick at
    // full reports completion rather than "nothing to do".
    owned.snap.self_.health = 1000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
    // ...and gets up from the meal.
    assert_eq!(
        owned.interface.last_event(),
        Some(playerbot_world::MockEvent::StandState(0)),
        "stands once full"
    );
}

/// A bot re-uses its food as soon as the food's aura is gone, not on a fixed timer: low-tier food
/// lasts ~18 s, and the old 25 s throttle sat a low-level bot ~7 s gaining nothing. While the aura
/// runs it does not re-use (that resets the regen tick), and it never re-uses within the short
/// gap that lets the aura land.
#[test]
fn a_bot_eats_again_when_its_food_aura_is_gone_not_on_a_timer() {
    const FOOD_SPELL: u32 = 433;
    let uses = |owned: &TestCtxOwned| {
        owned
            .interface
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::UseItem { .. }))
            .count()
    };
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .food_drink_in_bags(4540)
        .spell_info(
            FOOD_SPELL,
            playerbot_world::BotSpellInfo {
                id: FOOD_SPELL,
                is_valid: true,
                effect_apply_aura_name: [84, 0, 0],
                ..playerbot_world::BotSpellInfo::default()
            },
        )
        .build();
    owned.snap.self_.health = 300;
    owned.snap.self_.max_health = 1000;
    owned.snap.self_.power_type = 1;
    assert_eq!(Bt::Consumables.tick(&mut owned.ctx()), BtResult::Running);
    assert_eq!(uses(&owned), 1, "sits down to eat");
    // 1 s later: inside the landing gap, no re-use.
    owned.time_ms += 1_000;
    let _ = Bt::Consumables.tick(&mut owned.ctx());
    assert_eq!(uses(&owned), 1, "no re-use while the aura lands");
    // The aura is up: hold while it runs, however long.
    let me = owned.interface.bot_self();
    owned.interface.with_state(|s| {
        s.auras.insert(
            me,
            vec![playerbot_world::BotAuraInfo {
                spell_id: FOOD_SPELL,
                ..playerbot_world::BotAuraInfo::default()
            }],
        );
    });
    owned.time_ms += 15_000;
    let _ = Bt::Consumables.tick(&mut owned.ctx());
    assert_eq!(uses(&owned), 1, "no re-use while the food aura runs");
    // The aura runs out at ~18 s: eat again at once, well before the old 25 s timer.
    owned.interface.with_state(|s| {
        s.auras.remove(&me);
    });
    owned.time_ms += 3_000;
    let _ = Bt::Consumables.tick(&mut owned.ctx());
    assert_eq!(uses(&owned), 2, "eats again once the aura is gone");
}

/// The live death: a wild warlock sat down to drink on the Goldshire road and the passing Defias
/// Bandit took it. A wild solo bot steps out of a mob's aggro reach before it eats or drinks.
#[test]
fn a_wild_bot_eats_out_of_a_mobs_reach() {
    const BANDIT: UnitHandle = 610;
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .food_drink_in_bags(4540)
        .unit(
            BANDIT,
            playerbot_world::MockUnit {
                is_alive: true,
                level: 12,
                pos: playerbot_world::BotPosition {
                    x: 8.0,
                    ..playerbot_world::BotPosition::default()
                },
                ..playerbot_world::MockUnit::default()
            },
        )
        .aggro_reach(BANDIT, 18.0)
        .build();
    owned.nearby = vec![BANDIT];
    owned.snap.self_.health = 500;
    owned.snap.self_.max_health = 1000;
    assert_eq!(Bt::Consumables.tick(&mut owned.ctx()), BtResult::Running);
    let step = owned
        .interface
        .events()
        .iter()
        .find_map(|e| match e {
            MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
            _ => None,
        })
        .expect("it walks out of reach first");
    assert!(
        (step.0 - 8.0).hypot(step.1) > 18.0 + crate::world::wild::AGGRO_MARGIN,
        "out of the bandit's reach: {step:?}"
    );
    assert!(
        !owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::UseItem { .. })),
        "and does not eat in reach"
    );
}

/// A member of a bot-led run gets up from its drink with mana for the next pull: the whole group
/// stands on it. A bot on its own drinks on to a full bar.
#[test]
fn a_member_of_a_led_run_gets_up_with_mana_for_the_next_pull() {
    let drinking = |led: bool| {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().food_drink_in_bags(159).build();
        owned.snap.self_.health = 1000;
        owned.snap.self_.max_health = 1000;
        owned.snap.self_.mana = 850;
        owned.snap.self_.max_mana = 1000;
        owned.snap.self_.power_type = 0;
        owned.blackboard.set(
            crate::engine::blackboard::Key::RecoverActiveMs,
            crate::engine::blackboard::Value::U64(owned.time_ms),
        );
        if led {
            owned.settings.coordinator.follow_leader = Some(77);
        }
        Bt::Consumables.tick(&mut owned.ctx())
    };
    assert_eq!(drinking(true), BtResult::Success, "up at 85% in a led run");
    assert_eq!(
        drinking(false),
        BtResult::Running,
        "on its own it drinks on"
    );
}

/// A bot wearing all four of its bags, with room in them, loots: the worn-bag slot count is not how
/// full it is. Only a full inventory stops it.
#[test]
fn a_bot_with_room_in_its_worn_bags_loots_and_a_full_one_does_not() {
    const CORPSE: u64 = 900;
    let looting = |used: u8| {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().nearby_lootable(vec![CORPSE]).build();
        owned.snap.bag_space_pct = used;
        Bt::LootNearest.tick(&mut owned.ctx())
    };
    assert_ne!(looting(60), BtResult::Failure, "room in the bags: it goes");
    assert_eq!(looting(100), BtResult::Failure, "no room: it does not");
}

#[test]
fn mode_condition() {
    use Bt::*;
    let tree = ModeIs(BehaviorMode::Stay);
    let mut owned = TestCtxOwned::new();
    owned.settings.mode = BehaviorMode::Stay;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);

    owned.settings.mode = BehaviorMode::Follow;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn setting_enabled() {
    use Bt::*;
    let tree = SettingEnabled(Setting::AutoLoot);
    let mut owned = TestCtxOwned::new();
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success); // default is true

    owned.settings.auto_loot = false;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);
}

// ── RPG wander (stateful destination) ────────────────────────────────

#[test]
fn rpg_wander_commits_destination_on_first_tick() {
    use crate::engine::blackboard::Key;

    let mut iface = MockWorld::new().with_wander_point(100.0, 200.0, 50.0);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos.x = 0.0;
    owned.snap.self_.pos.y = 0.0;
    owned.snap.self_.pos.z = 50.0;

    let mut bb = owned.blackboard;
    let mut timers = owned.timers;
    let mut throttles = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut bb,
        &mut timers,
        &mut throttles,
        &mut threat_log,
        &mut hazards,
    );

    assert_eq!(Bt::RpgWander.tick(&mut ctx), BtResult::Running);
    assert_eq!(
        ctx.blackboard
            .get_vec3(Key::RpgWanderDest)
            .map(|(x, y, _)| (x, y)),
        Some((100.0, 200.0))
    );
}

#[test]
fn rpg_wander_keeps_destination_while_in_transit() {
    use crate::engine::blackboard::{Key, Value};

    // Pre-populate a saved destination far from current position.
    let mut iface = MockWorld::new().with_wander_point(999.0, 999.0, 50.0);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos.x = 0.0;
    owned.snap.self_.pos.y = 0.0;
    owned
        .blackboard
        .set(Key::RpgWanderDest, Value::Vec3(100.0, 200.0, 50.0));
    iface.apply_test_world(&owned.snap);

    let mut bb = owned.blackboard;
    let mut timers = owned.timers;
    let mut throttles = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut bb,
        &mut timers,
        &mut throttles,
        &mut threat_log,
        &mut hazards,
    );

    assert_eq!(Bt::RpgWander.tick(&mut ctx), BtResult::Running);
    // Must not have been rerolled to the interface's wander_point.
    assert_eq!(
        ctx.blackboard
            .get_vec3(Key::RpgWanderDest)
            .map(|(x, y, _)| (x, y)),
        Some((100.0, 200.0))
    );
}

#[test]
fn rpg_wander_clears_destination_on_arrival() {
    use crate::engine::blackboard::{Key, Value};

    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    // Position is essentially at the saved destination.
    owned.snap.self_.pos.x = 100.5;
    owned.snap.self_.pos.y = 200.5;
    owned
        .blackboard
        .set(Key::RpgWanderDest, Value::Vec3(100.0, 200.0, 50.0));
    iface.apply_test_world(&owned.snap);

    let mut bb = owned.blackboard;
    let mut timers = owned.timers;
    let mut throttles = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut bb,
        &mut timers,
        &mut throttles,
        &mut threat_log,
        &mut hazards,
    );

    assert_eq!(Bt::RpgWander.tick(&mut ctx), BtResult::Success);
    assert!(matches!(
        ctx.blackboard.get(Key::RpgWanderDest),
        crate::engine::blackboard::Value::None
    ));
}

// ── Throttle running-transparency ────────────────────────────────────

#[test]
fn throttle_bypasses_cooldown_while_child_running() {
    use crate::engine::blackboard::{Key, Value};

    // Wrap a stateful RpgWander in a throttle so we can observe that the
    // throttle ticks the child on consecutive ticks even though the
    // cooldown window has not yet elapsed.
    let tree = Bt::throttle(10_000, Bt::RpgWander);
    let mut iface = MockWorld::new().with_wander_point(100.0, 200.0, 50.0);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos.x = 0.0;
    owned.snap.self_.pos.y = 0.0;

    let mut bb = owned.blackboard;
    let mut timers = owned.timers;
    let mut throttles = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut bb,
        &mut timers,
        &mut throttles,
        &mut threat_log,
        &mut hazards,
    );

    // Tick 1: picks dest, move_to → Running, throttle marks fired+running.
    ctx.server_time_ms = 10_000;
    assert_eq!(tree.tick(&mut ctx), BtResult::Running);
    assert_eq!(
        ctx.blackboard
            .get_vec3(Key::RpgWanderDest)
            .map(|(x, y, _)| (x, y)),
        Some((100.0, 200.0))
    );

    // Tick 2: cooldown not elapsed, but child was Running last tick, so
    // throttle must bypass the check and keep ticking. Without the fix
    // this would return Failure and the Sel parent would fall through.
    ctx.server_time_ms = 10_500;
    assert_eq!(tree.tick(&mut ctx), BtResult::Running);

    // Place bot at destination. Next tick child returns Success and the
    // running flag clears.
    ctx.blackboard
        .set(Key::RpgWanderDest, Value::Vec3(100.0, 200.0, 0.0));
    // Simulate arrival by tweaking the snap — we can't mutate snap
    // through the ctx borrow, so this case is covered by the dedicated
    // `rpg_wander_clears_destination_on_arrival` test above.
}

#[test]
fn tick_follow_fails_without_any_target() {
    // Solo bot: no master, no group tank, empty group → Failure so the
    // selector in the per-mode dispatch falls through to RPG/Grind.
    let mut owned = TestCtxOwned::new();
    let result = tick_follow(&mut owned.ctx());
    assert_eq!(result, BtResult::Failure);
}

#[test]
fn tick_follow_succeeds_with_master_in_range() {
    // Master set, default MockWorld returns unit_dist = 10.0 which is
    // > REFOLLOW_THRESHOLD (8.0), so the follow path kicks in and we get
    // Success back. This also exercises the formation dispatch path:
    // `Near` is the default formation and produces a `Position` output,
    // which goes through `interface.move_to` (stub returns true).
    let mut owned = TestCtxOwned::new();
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(0xDEAD_BEEF);
    ctx.bot_handle = 0x1234_5678;
    assert_eq!(tick_follow(&mut ctx), BtResult::Success);
}

#[test]
fn tick_follow_is_sticky_when_close_to_target() {
    // Master in chase range → don't re-issue, just return Success.
    // The existing MockWorld has a configurable `unit_dist`; set it
    // below the re-follow threshold and make sure we still report
    // Success (bot is already following) without needing to dispatch a
    // formation at all.
    use playerbot_world::MockWorld;
    let mut iface = MockWorld::new().with_unit_dist(2.0);
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.master_guid = Some(0xDEAD_BEEF);
    ctx.bot_handle = 0x1234_5678;
    assert_eq!(tick_follow(&mut ctx), BtResult::Success);
}

#[test]
fn tick_follow_hands_a_far_master_to_the_core_travel_executor() {
    // A master farther than FAR_FOLLOW_RANGE (here 3000 > 1500 yd) must NOT be walked to and must
    // NOT be orchestrated in the BT: `tick_follow` hands the master's location to the CORE travel
    // executor (`set_travel_target`) and returns Running — the executor plans a route once and
    // drives it. It never teleports and never re-decides per tick.
    use playerbot_world::MockWorld;
    let mut iface = MockWorld::new().with_unit_dist(3000.0);
    let mut owned = TestCtxOwned::new();
    {
        let mut ctx = make_test_ctx_with(
            &owned.nearby,
            &owned.attackers,
            &mut iface,
            &mut owned.blackboard,
            &mut owned.timers,
            &mut owned.throttles,
            &mut owned.threat_log,
            &mut owned.hazards,
        );
        ctx.master_guid = Some(0xDEAD_BEEF);
        ctx.bot_handle = 0x1234_5678;
        assert_eq!(tick_follow(&mut ctx), BtResult::Running);
    }
    assert!(
        iface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::SetTravelTarget { .. })),
        "a far master must be handed to the core travel executor via set_travel_target"
    );
}

#[test]
fn tick_follow_hands_a_cross_continent_master_to_the_core_travel_executor() {
    // The master is on a DIFFERENT map (continent). Movement across it is a CORE operation, so the
    // follower hands the master's true location to the travel executor (which routes it by
    // boat/zeppelin/taxi, deterministically) and returns Running — it never teleports/warps, and
    // observation no longer matters (the executor drives the visible boat route either way).
    use playerbot_world::MockWorld;
    let mut iface = MockWorld::new()
        .with_unit_dist(2.0)
        .with_master_location(1, 1629.36, -4373.39, 31.27);
    let mut owned = TestCtxOwned::new();
    {
        let mut ctx = make_test_ctx_with(
            &owned.nearby,
            &owned.attackers,
            &mut iface,
            &mut owned.blackboard,
            &mut owned.timers,
            &mut owned.throttles,
            &mut owned.threat_log,
            &mut owned.hazards,
        );
        ctx.master_guid = Some(0xDEAD_BEEF);
        ctx.bot_handle = 0x1234_5678;
        assert_eq!(tick_follow(&mut ctx), BtResult::Running);
    }
    let events = iface.events();
    assert!(
        events.iter().any(|e| matches!(
            e,
            playerbot_world::MockEvent::SetTravelTarget { map: 1, .. }
        )),
        "a cross-continent master must be handed to the core travel executor on its true map"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::SummonToPlayer(_))),
        "the executor replaces the summon-teleport — no warp may fire"
    );
}

/// Run `tick_follow` once for a follower of `0xDEAD_BEEF` against `iface`, returning the result.
fn follow_once(iface: &mut playerbot_world::MockWorld) -> BtResult {
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.master_guid = Some(0xDEAD_BEEF);
    ctx.bot_handle = 0x1234_5678;
    tick_follow(&mut ctx)
}

/// The `SetTravelTarget` destinations `iface` recorded.
fn travel_targets(iface: &playerbot_world::MockWorld) -> Vec<(u32, f32, f32)> {
    iface
        .events()
        .iter()
        .filter_map(|e| match e {
            playerbot_world::MockEvent::SetTravelTarget { map, x, y, .. } => Some((*map, *x, *y)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_master_that_cannot_be_seen_or_located_is_waited_for_not_travelled_to_at_the_bots_feet() {
    // The leader is off this map (`unit_distance` = MAX, as the native world reports an absent
    // unit) and its location is unknown — offline, or mid-transfer. `unit_position` of an absent
    // unit is the bot's OWN spot, so travelling there is a no-op loop forever. Hold instead.
    let mut iface = playerbot_world::MockWorld::new().with_unit_dist(f32::MAX);
    assert_eq!(follow_once(&mut iface), BtResult::Success);
    assert!(
        travel_targets(&iface).is_empty(),
        "no travel target may be set for an unknown master position: {:?}",
        travel_targets(&iface)
    );
}

#[test]
fn a_dead_masters_follower_goes_to_the_corpse_and_waits_there() {
    use playerbot_world::{BotPosition, FollowAim};
    let corpse = |x: f32| {
        FollowAim::Corpse(BotPosition {
            x,
            y: 0.0,
            z: 0.0,
            o: 0.0,
            map_id: 0,
        })
    };
    // Far from the corpse (the ghost is 3y away at the graveyard): travel to the corpse.
    let mut far = playerbot_world::MockWorld::new()
        .with_unit_dist(3.0)
        .with_master_follow_aim(corpse(200.0));
    assert_eq!(follow_once(&mut far), BtResult::Running);
    assert_eq!(travel_targets(&far), vec![(0, 200.0, 0.0)]);
    // Within spell distance of the corpse: hold there, chase nothing.
    let mut near = playerbot_world::MockWorld::new()
        .with_unit_dist(3.0)
        .with_master_follow_aim(corpse(10.0));
    assert_eq!(follow_once(&mut near), BtResult::Success);
    assert!(travel_targets(&near).is_empty());
    assert!(
        !near
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::Follow { .. })),
        "the follower must not trail the ghost"
    );
}

#[test]
fn a_flying_masters_follower_heads_for_the_landing_point() {
    use playerbot_world::{BotPosition, FollowAim};
    // The master is still close (it just took off) — the follower aims at where it lands.
    let mut iface = playerbot_world::MockWorld::new()
        .with_unit_dist(20.0)
        .with_master_follow_aim(FollowAim::TaxiEnd(BotPosition {
            x: 4000.0,
            y: 100.0,
            z: 0.0,
            o: 0.0,
            map_id: 0,
        }));
    assert_eq!(follow_once(&mut iface), BtResult::Running);
    assert_eq!(travel_targets(&iface), vec![(0, 4000.0, 100.0)]);
}

#[test]
fn a_travelling_bot_leader_is_met_at_its_destination_only_beyond_sight() {
    use playerbot_world::{BotPosition, FollowAim};
    let dest = FollowAim::LeaderDestination(BotPosition {
        x: 900.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    });
    // In sight: plain follow of the leader, no travel.
    let mut close = playerbot_world::MockWorld::new()
        .with_unit_dist(20.0)
        .with_master_follow_aim(dest);
    assert_eq!(follow_once(&mut close), BtResult::Success);
    assert!(travel_targets(&close).is_empty());
    // Beyond sight: head for where the leader is going, not where it was.
    let mut far = playerbot_world::MockWorld::new()
        .with_unit_dist(300.0)
        .with_master_follow_aim(dest);
    assert_eq!(follow_once(&mut far), BtResult::Running);
    assert_eq!(travel_targets(&far), vec![(0, 900.0, 0.0)]);
}

// ── target / location / group condition leaves ─────────────────

/// Build a `TickContext` backed by the owned test state **and** a
/// custom interface, preserving `owned.settings`. The standard
/// `make_test_ctx_with` helper hardcodes a static default settings
/// reference, which doesn't work for tests that need both a custom
/// interface and custom settings (e.g. `preferred_rti_icon`,
/// `protect_target`, `mode`). This helper bridges that gap.
fn ctx_with_iface<'a, W: playerbot_world::World + ApplyTestWorld>(
    owned: &'a mut TestCtxOwned,
    iface: &'a mut W,
) -> TickContext<'a, W> {
    iface.apply_test_world(&owned.snap);
    let bot_handle = iface.bot_self();
    TickContext {
        nearby: &owned.nearby,
        attackers: &owned.attackers,
        group_state: None,
        group_handle: None,
        interface: iface,
        blackboard: &mut owned.blackboard,
        timers: &mut owned.timers,
        throttles: &mut owned.throttles,
        threat_log: &mut owned.threat_log,
        hazards: &mut owned.hazards,
        server_time_ms: owned.time_ms,
        elapsed_ms: 100,
        minimal: false,
        bot_handle,
        master_guid: None,
        active_fsm: crate::engine::macro_fsm::ActiveFsm::World,
        encounter: None,
        class: PlayerClass::Warrior,
        role: BotRole::DPS,
        settings: &owned.settings,
        #[cfg(feature = "bot-debug")]
        monitor_trace: None,
        #[cfg(feature = "bot-debug")]
        decisions: None,
        pending_target: std::cell::Cell::new(None),
        held_off: std::cell::Cell::new(None),
    }
}

bitflags::bitflags! {
    /// Canned return values for the bool-returning action methods on
    /// `BtTestWorld`. Default = the mock's happy/neutral path
    /// (`SET_TARGET_ICON | USE_ITEM`); a test toggles bits to drive the
    /// failure branches.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ActionResults: u16 {
        const AUTO_SHOOT          = 1 << 0;
        const SET_TARGET_ICON     = 1 << 1;
        const USE_TRINKET         = 1 << 2;
        const USE_ITEM            = 1 << 3;
        const ACCEPT_GROUP_INVITE = 1 << 4;
        const LEAVE_GROUP         = 1 << 5;
        const ACCEPT_READY_CHECK  = 1 << 6;
        const ACCEPT_TRADE        = 1 << 7;
        const ACCEPT_DUEL         = 1 << 8;
        const DECLINE_DUEL        = 1 << 9;
        const ACCEPT_SUMMON       = 1 << 10;
        const USE_MEETING_STONE   = 1 << 11;
        const TAUNT               = 1 << 12;
    }
}
/// Local mock that lets the BT condition tests inject unit snapshots,
/// tank/healer handles, LOS flags, and unit distances. Only the
/// methods the the condition handlers touch are overridden — everything else
/// falls through to the surrounding `MockWorld`-style defaults.
#[expect(
    clippy::struct_excessive_bools,
    reason = "test fixture: independent per-method toggles, not a domain type"
)]
struct BtTestWorld {
    target_unit: MockUnit,
    protect_unit: MockUnit,
    tank: Option<UnitHandle>,
    healer: Option<UnitHandle>,
    has_los: bool,
    unit_distance: f32,
    /// Kind byte returned for any handle passed to `unit_kind`
    /// (0=other, 1=player, 2=pet, 3=critter). `BtTestWorld` doesn't
    /// bother with per-handle discrimination since each test only
    /// exercises a single target.
    target_kind: u8,
    /// dispel result — `Some((handle, spell))` → returned
    /// whenever the `dispel_mask` argument's bits overlap
    /// `dispel_mask_filter` (or `dispel_mask_filter == 0`, which
    /// means "any school"). Lets tests exercise the school filter
    /// gate without bringing up a full spell store.
    dispel_result: Option<(UnitHandle, SpellId)>,
    dispel_mask_filter: u8,
    /// dead party member handle (None = nobody to res).
    dead_member: Option<UnitHandle>,
    /// party-member snapshots keyed by handle — populated by
    /// `PartyMemberNeedsHeal` tests so `find_heal_target` sees a
    /// wounded member.
    group_snapshots: std::collections::HashMap<UnitHandle, MockUnit>,
    /// The bot's combat pet handle (`0` = none); its `MockUnit` is read from
    /// `group_snapshots` like any other unit. Lets heal-target tests exercise
    /// the pet-as-heal-candidate path.
    pet_handle: UnitHandle,
    /// Whether the dead bot has a corpse (`get_corpse_position`, reported at the origin). Lets
    /// spirit-healer tests distinguish the corpse-run path from the no-corpse / long-dead gates.
    corpse_present: bool,
    /// The bot's released graveyard (`bot_graveyard_position`) for the enemies-near heuristics.
    graveyard_pos: Option<playerbot_world::BotPosition>,
    /// Whether the bot is under a real-player master (`factory_has_real_player_master`). Lets the
    /// spirit-healer tests exercise the wait-for-master gate and its hard-give-up override.
    has_real_player_master: bool,
    /// Whether the bot plays a player's own character (`self_is_owned_character`).
    owned_character: bool,
    /// Per-owner active combat pet handles for `unit_pet_handle`. Lets buff-target tests give a
    /// group member a pet (the pet's `MockUnit` lives in `group_snapshots` like any unit).
    member_pets: std::collections::HashMap<UnitHandle, UnitHandle>,
    /// Hostile units returned by `get_nearby_units(_, true)` — lets PvP tests place enemy
    /// players in range. Their `MockUnit` (health/alive) lives in `group_snapshots`.
    nearby_hostiles: Vec<UnitHandle>,
    /// Per-`(target, unit)` threat for `get_unit_threat` (default `0.0`). Lets the threat-strategy
    /// tests give the bot and a tank distinct threat on an attacker.
    unit_threats: std::collections::HashMap<(UnitHandle, UnitHandle), f32>,
    /// Handles `unit_kind` should report as players (`1`); all others report `0`.
    player_handles: std::collections::HashSet<UnitHandle>,
    /// The bot's live-duel opponent for `bot_duel_opponent` (`0` = no duel).
    duel_opponent: UnitHandle,
    /// Bot/group/zone context pushed in by `ApplyTestWorld`: the bot's own
    /// state (handle 0) plus the group/instance/zone the `bot_*` accessors
    /// report.
    applied: std::cell::RefCell<MockBot>,
    /// The rank `highest_known_rank` resolves every spell to (`None` = identity, the default).
    known_rank: Option<SpellId>,
    /// Units `cast_spell` refuses (out of range / out of sight stand-ins).
    refuse_casts_on: Vec<UnitHandle>,
    /// Every cast `cast_spell` accepted, in order.
    casts: Vec<(SpellId, UnitHandle)>,
    /// item id returned from `find_potion_in_bags(0)` (buff
    /// category). `0` = no potion available.
    buff_potion_id: u32,
    /// shared potion cooldown state.
    potion_cd_ready: bool,
    /// 11d: PvP flag.
    pvp_flagged: bool,
    /// 11d: encoded duel state (0=none, 1=challenged, 2=in progress).
    duel_state: u8,
    /// 11d: faction → rank map. Missing entries fall back to 3
    /// (neutral), matching the FFI contract.
    rep_ranks: std::collections::HashMap<u32, u8>,
    /// 11e: item id → count map for `bot_item_count`. Missing
    /// entries resolve to `0` (`PlayerBots` contract for items not in bags).
    item_counts: std::collections::HashMap<u32, u32>,
    /// 11e: spells the bot "knows" for `knows_spell` / `HasRecipe`.
    /// Empty set means the bot knows nothing — overrides the trait
    /// default of `true` so the negative branch is testable.
    known_spells: std::collections::HashSet<u32>,
    /// 11e: quest log entries returned from `get_quest_log`. Empty
    /// = no quests (fresh character).
    quest_log: Vec<playerbot_world::BotQuestInfo>,
    results: ActionResults,
    /// 11g: raid-icon → unit map returned from
    /// `get_unit_with_raid_icon`. Keys use the FFI convention
    /// (1..=8, star..skull), not the 0..=7 settings convention —
    /// the BT handlers translate at the boundary. Missing keys
    /// resolve to `None`.
    raid_icon_units: std::collections::HashMap<u8, UnitHandle>,
    /// 11g: records of `(target, icon)` tuples passed to
    /// `group_set_target_icon`, appended in call order. Tests
    /// read this to assert the BT handler marked the right
    /// target with the right icon. `group_set_target_icon`
    /// returns `set_target_icon_result` regardless of whether
    /// the call was recorded.
    set_target_icon_log: std::cell::RefCell<Vec<(UnitHandle, u8)>>,
    /// 11h: utility potion item id returned from
    /// `find_potion_in_bags(1)`. `0` = no potion available.
    utility_potion_id: u32,
    /// 11h: log of `use_item` calls (`item_id` values, in order).
    use_item_log: std::cell::RefCell<Vec<u32>>,
    /// Log of `bot_give_shared_item` calls (`(receiver, item_id, amount)`),
    /// in order. The override returns `true` so a present share target
    /// transfers successfully.
    give_shared_item_log: std::cell::RefCell<Vec<(UnitHandle, u32, u32)>>,
    /// `bot_pending_trade_offer` result — a real player's pending trade. `None` = no offer.
    pending_trade_offer: Option<playerbot_world::BotTradeOffer>,
    /// Log of `bot_accept_trade_add_discount` calls (`(trader, delta)`), in order.
    accept_trade_discount_log: std::cell::RefCell<Vec<(u64, i32)>>,
}

impl BtTestWorld {
    fn new() -> Self {
        Self {
            target_unit: MockUnit::default(),
            protect_unit: MockUnit::default(),
            tank: None,
            healer: None,
            has_los: true,
            unit_distance: 10.0,
            target_kind: 0,
            dispel_result: None,
            dispel_mask_filter: 0,
            dead_member: None,
            group_snapshots: std::collections::HashMap::new(),
            pet_handle: 0,
            corpse_present: false,
            graveyard_pos: None,
            has_real_player_master: false,
            owned_character: false,
            member_pets: std::collections::HashMap::new(),
            nearby_hostiles: Vec::new(),
            unit_threats: std::collections::HashMap::new(),
            player_handles: std::collections::HashSet::new(),
            duel_opponent: 0,
            applied: std::cell::RefCell::new(MockBot::default()),
            known_rank: None,
            refuse_casts_on: Vec::new(),
            casts: Vec::new(),
            buff_potion_id: 0,
            potion_cd_ready: true,
            pvp_flagged: false,
            duel_state: 0,
            rep_ranks: std::collections::HashMap::new(),
            item_counts: std::collections::HashMap::new(),
            known_spells: std::collections::HashSet::new(),
            quest_log: Vec::new(),
            results: ActionResults::SET_TARGET_ICON
                .union(ActionResults::USE_ITEM)
                .union(ActionResults::TAUNT),
            raid_icon_units: std::collections::HashMap::new(),
            set_target_icon_log: std::cell::RefCell::new(Vec::new()),
            utility_potion_id: 0,
            use_item_log: std::cell::RefCell::new(Vec::new()),
            give_shared_item_log: std::cell::RefCell::new(Vec::new()),
            pending_trade_offer: None,
            accept_trade_discount_log: std::cell::RefCell::new(Vec::new()),
        }
    }
}

impl BtTestWorld {
    fn unit_state(&self, h: UnitHandle) -> MockUnit {
        match h {
            0 => self.applied.borrow().self_,
            1 => self.target_unit,
            2 => self.protect_unit,
            h => self.group_snapshots.get(&h).copied().unwrap_or_default(),
        }
    }
}

impl ApplyTestWorld for BtTestWorld {
    fn apply_test_world(&mut self, world: &MockBot) {
        *self.applied.borrow_mut() = world.clone();
    }
}

impl playerbot_world::World for BtTestWorld {
    fn bot_self(&self) -> UnitHandle {
        0
    }
    fn unit_health(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).health
    }
    fn unit_max_health(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).max_health
    }
    fn unit_mana(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).mana
    }
    fn unit_max_mana(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).max_mana
    }
    fn unit_power_type(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).power_type
    }
    fn unit_class(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).class_id
    }
    fn unit_race(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).race_id
    }
    fn unit_level(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).level
    }
    fn unit_team(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).team
    }
    fn unit_role(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).role
    }
    fn unit_combo_points(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).combo_points
    }
    fn unit_shapeshift_form(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).shapeshift_form
    }
    fn unit_position(&self, unit: UnitHandle) -> playerbot_world::BotPosition {
        self.unit_state(unit).pos
    }
    fn unit_is_alive(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_alive
    }
    fn pet_handle(&self) -> UnitHandle {
        self.pet_handle
    }
    fn get_corpse_position(&self) -> Option<playerbot_world::BotPosition> {
        self.corpse_present
            .then(playerbot_world::BotPosition::default)
    }
    fn factory_has_real_player_master(&self) -> bool {
        self.has_real_player_master
    }
    fn self_is_owned_character(&self) -> bool {
        self.owned_character
    }
    fn bot_graveyard_position(&self) -> Option<playerbot_world::BotPosition> {
        self.graveyard_pos
    }
    fn unit_pet_handle(&self, owner: UnitHandle) -> UnitHandle {
        self.member_pets.get(&owner).copied().unwrap_or(0)
    }
    fn unit_is_ghost(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_ghost
    }
    fn unit_on_taxi(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).on_taxi
    }
    fn unit_in_combat(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).in_combat
    }
    fn unit_is_casting(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_casting
    }
    fn unit_is_moving(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_moving
    }
    fn unit_is_channeling(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_channeling
    }
    fn unit_casting_spell_id(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).casting_spell_id
    }
    fn unit_casting_progress(&self, unit: UnitHandle) -> f32 {
        self.unit_state(unit).casting_progress
    }
    fn unit_current_target(&self, unit: UnitHandle) -> UnitHandle {
        self.unit_state(unit).current_target
    }
    fn unit_aura_state_mask(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).aura_state_mask
    }
    fn unit_npc_entry(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).npc_entry
    }
    fn unit_is_mounted(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_mounted
    }
    fn unit_creature_type(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).creature_type
    }
    fn bot_group_members(&self) -> playerbot_world::UnitList {
        let w = self.applied.borrow();
        let members: Vec<UnitHandle> = w
            .group_members
            .iter()
            .take(w.group_size as usize)
            .copied()
            .filter(|&h| h != 0)
            .collect();
        playerbot_world::OwnedList::from(members)
    }
    fn bot_group_size(&self) -> u8 {
        self.applied.borrow().group_size
    }
    fn bot_instance_id(&self) -> u32 {
        self.applied.borrow().instance_id
    }
    fn bot_zone_id(&self) -> u32 {
        self.applied.borrow().zone_id
    }
    fn bot_area_id(&self) -> u32 {
        self.applied.borrow().area_id
    }
    fn bot_server_time_ms(&self) -> u64 {
        self.applied.borrow().server_time_ms
    }
    fn bot_is_leader(&self) -> bool {
        self.applied.borrow().is_leader
    }
    fn bot_subgroup(&self) -> u8 {
        self.applied.borrow().subgroup
    }
    fn bot_is_raid_group(&self) -> bool {
        self.applied.borrow().is_raid_group
    }
    fn bot_in_guild(&self) -> bool {
        self.applied.borrow().in_guild
    }
    fn bot_give_shared_item(&mut self, receiver: UnitHandle, item_id: u32, amount: u32) -> bool {
        self.give_shared_item_log
            .borrow_mut()
            .push((receiver, item_id, amount));
        true
    }
    fn bot_pending_trade_offer(&self) -> Option<playerbot_world::BotTradeOffer> {
        self.pending_trade_offer
    }
    fn bot_accept_trade_add_discount(&mut self, trader: u64, delta: i32) -> bool {
        self.accept_trade_discount_log
            .borrow_mut()
            .push((trader, delta));
        true
    }
    fn bot_is_guild_leader(&self) -> bool {
        self.applied.borrow().is_guild_leader
    }
    fn bot_guild_id(&self) -> u32 {
        self.applied.borrow().guild_id
    }
    fn bot_durability_pct(&self) -> u8 {
        self.applied.borrow().durability_pct
    }
    fn bot_bag_space_pct(&self) -> u8 {
        self.applied.borrow().bag_space_pct
    }
    fn bot_equip_gear_score(&self) -> u32 {
        self.applied.borrow().equip_gear_score
    }
    fn bot_is_overworld(&self) -> bool {
        self.applied.borrow().is_overworld
    }
    fn bot_map_name_lower(&self) -> String {
        self.applied.borrow().map_name_lower.clone()
    }
    fn bot_area_name_lower(&self) -> String {
        self.applied.borrow().area_name_lower.clone()
    }
    fn bot_guild_name(&self) -> String {
        self.applied.borrow().guild_name.clone()
    }
    fn bot_guild_rank_name(&self) -> String {
        self.applied.borrow().guild_rank_name.clone()
    }
    fn bot_current_quest_ids(&self) -> playerbot_world::OwnedList<u32> {
        let w = self.applied.borrow();
        let ids: Vec<u32> = w
            .current_quest_ids
            .iter()
            .take(w.current_quest_count as usize)
            .copied()
            .filter(|&q| q != 0)
            .collect();
        playerbot_world::OwnedList::from(ids)
    }
    fn bot_just_leveled(&self) -> u8 {
        self.applied.borrow().just_leveled
    }
    fn bot_raid_target_icon(&self, icon: u8) -> UnitHandle {
        self.applied
            .borrow()
            .group_raid_target_icons
            .get(icon as usize)
            .copied()
            .unwrap_or(0)
    }
    fn has_aura(&self, _: UnitHandle, _: SpellId) -> bool {
        false
    }
    fn get_aura(&self, _: UnitHandle, _: SpellId) -> Option<playerbot_world::BotAuraInfo> {
        None
    }
    fn get_auras(&self, _: UnitHandle) -> playerbot_world::AuraList {
        playerbot_world::AuraList::empty()
    }
    fn get_threat_list(&self, _: UnitHandle) -> playerbot_world::ThreatList {
        playerbot_world::ThreatList::empty()
    }
    fn get_unit_threat(&self, target: UnitHandle, unit: UnitHandle) -> f32 {
        self.unit_threats
            .get(&(target, unit))
            .copied()
            .unwrap_or(0.0)
    }
    fn unit_distance(&self, _: UnitHandle) -> f32 {
        self.unit_distance
    }
    fn can_cast(&self, _: SpellId, _: UnitHandle) -> bool {
        true
    }
    fn spell_cooldown_ms(&self, _: SpellId) -> u32 {
        0
    }
    fn has_los(&self, _: UnitHandle) -> bool {
        self.has_los
    }
    fn get_nearby_units(&self, _: f32, hostile: bool) -> playerbot_world::UnitList {
        if hostile {
            playerbot_world::OwnedList::from(self.nearby_hostiles.clone())
        } else {
            playerbot_world::UnitList::empty()
        }
    }
    fn get_behind_position(&self, _: UnitHandle, _: f32) -> playerbot_world::BotPosition {
        playerbot_world::BotPosition::default()
    }
    fn get_safe_position(&self, _: f32) -> Option<playerbot_world::BotPosition> {
        None
    }
    fn get_spread_position(
        &self,
        _: UnitHandle,
        _: f32,
        _: u8,
        _: u8,
    ) -> playerbot_world::BotPosition {
        playerbot_world::BotPosition::default()
    }
    fn can_reach(&self, _: f32, _: f32, _: f32) -> bool {
        true
    }
    fn cast_spell(&mut self, spell: SpellId, target: UnitHandle) -> bool {
        if self.refuse_casts_on.contains(&target) {
            return false;
        }
        self.casts.push((spell, target));
        true
    }
    fn highest_known_rank(&self, spell_id: SpellId) -> SpellId {
        self.known_rank.unwrap_or(spell_id)
    }
    fn cast_spell_pos(&mut self, _: SpellId, _: f32, _: f32, _: f32) -> bool {
        true
    }
    fn move_to(&mut self, _: f32, _: f32, _: f32) -> bool {
        true
    }
    fn follow(&mut self, _: UnitHandle, _: f32, _: f32) -> bool {
        true
    }
    fn stop_moving(&mut self) -> bool {
        true
    }
    fn attack(&mut self, _: UnitHandle) -> bool {
        true
    }
    fn select_target(&mut self, _: UnitHandle) -> bool {
        true
    }
    fn pet_attack(&mut self, _: UnitHandle) -> bool {
        true
    }
    fn auto_attack(&mut self, _: bool) -> bool {
        true
    }
    fn say(&mut self, _: &str, _: u32) -> bool {
        true
    }
    fn use_item(&mut self, item_id: playerbot_world::ItemId, _target: UnitHandle) -> bool {
        self.use_item_log.borrow_mut().push(item_id.raw());
        self.results.contains(ActionResults::USE_ITEM)
    }
    fn taunt(&mut self, _: UnitHandle) -> bool {
        self.results.contains(ActionResults::TAUNT)
    }
    fn group_get_tank(&self) -> Option<UnitHandle> {
        self.tank
    }
    fn group_get_healer(&self) -> Option<UnitHandle> {
        self.healer
    }
    fn group_get_role(&self, _: UnitHandle) -> playerbot_world::BotRole {
        playerbot_world::BotRole::default()
    }
    fn unit_kind(&self, unit: UnitHandle) -> u8 {
        if self.player_handles.contains(&unit) {
            1
        } else {
            self.target_kind
        }
    }
    fn bot_duel_opponent(&self) -> UnitHandle {
        self.duel_opponent
    }
    fn is_attackable(&self, _: UnitHandle) -> bool {
        true
    }
    // `is_attackable` implies `can_attack` (the picker test is the broad test narrowed).
    fn can_attack(&self, _: UnitHandle) -> bool {
        true
    }
    fn find_dispellable_target(&self, dispel_mask: u8) -> Option<(UnitHandle, SpellId)> {
        // Parity with the C++ side: `0` = any school. Otherwise only
        // return a hit when the caller's mask overlaps the mock's
        // configured filter.
        self.dispel_result?;
        if dispel_mask == 0
            || self.dispel_mask_filter == 0
            || (dispel_mask & self.dispel_mask_filter) != 0
        {
            self.dispel_result
        } else {
            None
        }
    }
    fn find_dead_party_member(&self) -> Option<UnitHandle> {
        self.dead_member
    }
    fn find_potion_in_bags(&self, category: u8) -> ItemId {
        match category {
            0 => ItemId(self.buff_potion_id),
            1 => ItemId(self.utility_potion_id),
            _ => ItemId(0),
        }
    }
    fn potion_cooldown_ready(&self) -> bool {
        self.potion_cd_ready
    }
    fn is_pvp_flagged(&self) -> bool {
        self.pvp_flagged
    }
    fn duel_state(&self) -> u8 {
        self.duel_state
    }
    fn reputation_rank(&self, faction_id: u32) -> u8 {
        self.rep_ranks.get(&faction_id).copied().unwrap_or(3)
    }
    fn bot_item_count(&self, item_id: ItemId) -> u32 {
        self.item_counts.get(&item_id.raw()).copied().unwrap_or(0)
    }
    fn knows_spell(&self, spell_id: SpellId) -> bool {
        self.known_spells.contains(&spell_id.raw())
    }
    fn get_quest_log(&self) -> playerbot_world::QuestLog {
        playerbot_world::QuestLog::from_boxed_slice(self.quest_log.clone().into_boxed_slice())
    }
    fn auto_shoot(&mut self, _target: UnitHandle) -> bool {
        self.results.contains(ActionResults::AUTO_SHOOT)
    }
    fn get_unit_with_raid_icon(&self, icon: u8) -> Option<UnitHandle> {
        self.raid_icon_units.get(&icon).copied()
    }
    fn group_set_target_icon(&mut self, target: UnitHandle, icon: u8) -> bool {
        self.set_target_icon_log.borrow_mut().push((target, icon));
        self.results.contains(ActionResults::SET_TARGET_ICON)
    }
    fn accept_group_invite(&mut self) -> bool {
        self.results.contains(ActionResults::ACCEPT_GROUP_INVITE)
    }
    fn leave_group(&mut self) -> bool {
        self.results.contains(ActionResults::LEAVE_GROUP)
    }
    fn accept_ready_check(&mut self) -> bool {
        self.results.contains(ActionResults::ACCEPT_READY_CHECK)
    }
    fn accept_trade(&mut self) -> bool {
        self.results.contains(ActionResults::ACCEPT_TRADE)
    }
    fn accept_duel(&mut self) -> bool {
        self.results.contains(ActionResults::ACCEPT_DUEL)
    }
    fn decline_duel(&mut self) -> bool {
        self.results.contains(ActionResults::DECLINE_DUEL)
    }
    fn accept_summon(&mut self) -> bool {
        self.results.contains(ActionResults::ACCEPT_SUMMON)
    }
    fn use_meeting_stone(&mut self) -> bool {
        self.results.contains(ActionResults::USE_MEETING_STONE)
    }
}

#[test]
fn target_casting_spell_matches_snapshot() {
    let spell = SpellId(12345);
    let mut mock = BtTestWorld::new();
    mock.target_unit.is_casting = true;
    mock.target_unit.casting_spell_id = spell.raw();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    mock.apply_test_world(&owned.snap);
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    assert_eq!(
        Bt::TargetCastingSpell(spell).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::TargetCastingSpell(SpellId(999)).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn target_casting_spell_fails_without_target() {
    let mut owned = TestCtxOwned::new();
    // current_target stays 0.
    assert_eq!(
        Bt::TargetCastingSpell(SpellId(1)).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn random_chance_bounds() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::RandomChance(0).tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert_eq!(
        Bt::RandomChance(100).tick(&mut owned.ctx()),
        BtResult::Success
    );
    assert_eq!(
        Bt::RandomChance(200).tick(&mut owned.ctx()),
        BtResult::Success
    );
}

#[test]
fn random_chance_is_deterministic_per_tick() {
    // Same (time, bot_handle, pct) must always yield the same result.
    let mut owned = TestCtxOwned::new();
    owned.time_ms = 42_000;
    let first = Bt::RandomChance(50).tick(&mut owned.ctx());
    let second = Bt::RandomChance(50).tick(&mut owned.ctx());
    assert_eq!(first, second);
}

#[test]
fn in_zone_and_in_map() {
    let mut owned = TestCtxOwned::new();
    owned.snap.zone_id = 1519;
    owned.snap.self_.pos.map_id = 0;
    assert_eq!(Bt::InZone(1519).tick(&mut owned.ctx()), BtResult::Success);
    assert_eq!(Bt::InZone(9999).tick(&mut owned.ctx()), BtResult::Failure);
    assert_eq!(Bt::InMap(0).tick(&mut owned.ctx()), BtResult::Success);
    assert_eq!(Bt::InMap(530).tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn rti_assist_target_valid_uses_preferred_icon() {
    let mut owned = TestCtxOwned::new();
    owned.snap.group_size = 2;
    owned.snap.group_raid_target_icons[7] = 0xABCD; // skull
    // Default preference is None → falls through to skull (7).
    assert_eq!(
        Bt::RtiAssistTargetValid.tick(&mut owned.ctx()),
        BtResult::Success
    );
    // Point preference at an empty slot — now fails.
    owned.settings.preferred_rti_icon = Some(4);
    assert_eq!(
        Bt::RtiAssistTargetValid.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn rti_cc_target_valid_uses_preferred_icon() {
    let mut owned = TestCtxOwned::new();
    owned.snap.group_size = 2;
    owned.snap.group_raid_target_icons[5] = 0xCAFE; // square
    assert_eq!(
        Bt::RtiCcTargetValid.tick(&mut owned.ctx()),
        BtResult::Success
    );
    owned.snap.group_raid_target_icons[5] = 0;
    assert_eq!(
        Bt::RtiCcTargetValid.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn party_no_tank_healer_requires_group() {
    // Solo bot → both fail (PlayerBots doesn't complain about missing tank
    // when you're alone).
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::PartyNoTank.tick(&mut owned.ctx()), BtResult::Failure);
    assert_eq!(Bt::PartyNoHealer.tick(&mut owned.ctx()), BtResult::Failure);

    // In a group, MockWorld returns None for both → Success.
    owned.snap.group_size = 3;
    assert_eq!(Bt::PartyNoTank.tick(&mut owned.ctx()), BtResult::Success);
    assert_eq!(Bt::PartyNoHealer.tick(&mut owned.ctx()), BtResult::Success);
}

#[test]
fn party_no_tank_is_false_when_tank_exists() {
    let mut mock = BtTestWorld::new();
    mock.tank = Some(0xDEAD);
    let mut owned = TestCtxOwned::new();
    owned.snap.group_size = 3;
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    assert_eq!(Bt::PartyNoTank.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn in_los_of_master_requires_master_and_los() {
    // No master → Failure.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::InLosOfMaster.tick(&mut owned.ctx()), BtResult::Failure);

    // Master set + MockWorld returns has_los=true → Success.
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(0xBEEF);
    assert_eq!(Bt::InLosOfMaster.tick(&mut ctx), BtResult::Success);

    // With BtTestWorld we can force has_los=false.
    let mut mock = BtTestWorld {
        has_los: false,
        ..BtTestWorld::new()
    };
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    ctx.master_guid = Some(0xBEEF);
    assert_eq!(Bt::InLosOfMaster.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn in_react_range_of_master_uses_distance() {
    let mut mock = BtTestWorld {
        unit_distance: 100.0,
        ..BtTestWorld::new()
    };
    let owned = TestCtxOwned::new();
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    ctx.master_guid = Some(0xBEEF);
    assert_eq!(Bt::InReactRangeOfMaster.tick(&mut ctx), BtResult::Success);
}

#[test]
fn in_react_range_of_master_fails_when_out_of_range() {
    let mut mock = BtTestWorld {
        unit_distance: 300.0,
        ..BtTestWorld::new()
    };
    let owned = TestCtxOwned::new();
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    ctx.master_guid = Some(0xBEEF);
    assert_eq!(Bt::InReactRangeOfMaster.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn is_following_master_mode_gated() {
    let mut owned = TestCtxOwned::new();
    // Default mode is Follow; no master set → Failure.
    owned.settings.mode = BehaviorMode::Follow;
    assert_eq!(
        Bt::IsFollowingMaster.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    // Master set → Success.
    {
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(0xFEED);
        assert_eq!(Bt::IsFollowingMaster.tick(&mut ctx), BtResult::Success);
    }
    // Mode not Follow → Failure even with master.
    owned.settings.mode = BehaviorMode::Stay;
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(0xFEED);
    assert_eq!(Bt::IsFollowingMaster.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn is_following_tank_requires_group_tank() {
    let mut mock = BtTestWorld::new();
    mock.tank = Some(0x1234);
    let mut owned = TestCtxOwned::new();
    owned.settings.mode = BehaviorMode::Follow;
    let mut bb = owned.blackboard;
    let mut tm = owned.timers;
    let mut th = owned.throttles;
    let mut threat_log = crate::engine::threat_log::ThreatLog::new();
    let mut hazards = crate::engine::hazards::HazardStore::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut mock,
        &mut bb,
        &mut tm,
        &mut th,
        &mut threat_log,
        &mut hazards,
    );
    ctx.bot_handle = 0x9999;
    assert_eq!(Bt::IsFollowingTank.tick(&mut ctx), BtResult::Success);
    // Tank == self → Failure.
    ctx.bot_handle = 0x1234;
    assert_eq!(Bt::IsFollowingTank.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn has_protect_target_damaged() {
    let mut mock = BtTestWorld::new();
    mock.protect_unit.is_alive = true;
    mock.protect_unit.health = 800;
    mock.protect_unit.max_health = 1000;
    let mut owned = TestCtxOwned::new();
    owned.settings.protect_target = Some(2);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::HasProtectTargetDamaged.tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn has_protect_target_damaged_at_full_hp_fails() {
    let mut mock = BtTestWorld::new();
    mock.protect_unit.is_alive = true;
    mock.protect_unit.health = 1000;
    mock.protect_unit.max_health = 1000;
    let mut owned = TestCtxOwned::new();
    owned.settings.protect_target = Some(2);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::HasProtectTargetDamaged.tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn has_protect_target_damaged_fails_without_target() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::HasProtectTargetDamaged.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

// ── target-type conditions ─────────────────────────────────────

#[test]
fn target_is_player_matches_unit_kind_1() {
    let mut mock = BtTestWorld {
        target_kind: 1,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::TargetIsPlayer.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::TargetIsPet.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::TargetIsCritter.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn target_is_pet_matches_unit_kind_2() {
    let mut mock = BtTestWorld {
        target_kind: 2,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::TargetIsPet.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::TargetIsPlayer.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::TargetIsCritter.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn target_is_critter_matches_unit_kind_3() {
    let mut mock = BtTestWorld {
        target_kind: 3,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::TargetIsCritter.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::TargetIsPlayer.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::TargetIsPet.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn target_type_conditions_fail_without_target() {
    // current_target = 0 → all three target-type gates short-circuit
    // to Failure regardless of what `unit_kind` would report.
    let mut mock = BtTestWorld {
        target_kind: 1,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    // Default snapshot has current_target == 0.
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::TargetIsPlayer.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::TargetIsPet.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::TargetIsCritter.tick(&mut ctx), BtResult::Failure);
}

// ── party / dispel / res / consumables ─────────────────────────

#[test]
fn party_member_needs_dispel_any_school() {
    // Mock has a hit, no filter → `Any` returns Success.
    let mut mock = BtTestWorld {
        dispel_result: Some((0x42, SpellId(100))),
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Any).tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn party_member_needs_dispel_empty_returns_failure() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Any).tick(&mut ctx),
        BtResult::Failure
    );
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Magic).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn party_member_needs_dispel_school_filter_matches() {
    // Mock carries a "curse" debuff; Magic request misses, Curse hits.
    let mut mock = BtTestWorld {
        dispel_result: Some((0x42, SpellId(100))),
        dispel_mask_filter: DispelSchool::Curse.mask(),
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Curse).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Magic).tick(&mut ctx),
        BtResult::Failure
    );
    // `Any` (mask 0) must still match — that's the parity contract
    // with the C++ side.
    assert_eq!(
        Bt::PartyMemberNeedsDispel(DispelSchool::Any).tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn dispel_school_mask_bits_match_server_layout() {
    // Magic=1, Curse=2, Disease=3, Poison=4 on the server → bits
    // 2/4/8/16. `Any` collapses to 0.
    assert_eq!(DispelSchool::Any.mask(), 0);
    assert_eq!(DispelSchool::Magic.mask(), 1 << 1);
    assert_eq!(DispelSchool::Curse.mask(), 1 << 2);
    assert_eq!(DispelSchool::Disease.mask(), 1 << 3);
    assert_eq!(DispelSchool::Poison.mask(), 1 << 4);
}

#[test]
fn party_member_needs_res_uses_dead_party_lookup() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    // No dead member → Failure.
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::PartyMemberNeedsRes.tick(&mut ctx), BtResult::Failure);
    }
    // Dead member handle set → Success.
    mock.dead_member = Some(0x7777);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::PartyMemberNeedsRes.tick(&mut ctx), BtResult::Success);
}

#[test]
fn resurrect_ignores_an_off_map_group_member() {
    // Regression: `unit_is_alive` reads FALSE for a member absent from this map, so the rez finder
    // offers an ALIVE master who is simply on another continent. `unit_distance` reads `f32::MAX`
    // for an off-map unit; casting Resurrection at it loops targetlessly and freezes a follower so
    // it never travels. tick_resurrect must not cast at an off-map / out-of-range target.
    let mut mock = BtTestWorld::new();
    mock.dead_member = Some(0x7777);
    mock.unit_distance = f32::MAX; // off this map
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Priest;
    assert_eq!(Bt::ResurrectParty.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn resurrect_casts_on_an_in_range_corpse() {
    // The positive path still works: a dead member present within resurrect range gets the cast.
    let mut mock = BtTestWorld::new();
    mock.dead_member = Some(0x7777);
    mock.unit_distance = 10.0; // present on this map, in range
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Priest;
    assert_eq!(Bt::ResurrectParty.tick(&mut ctx), BtResult::Success);
}

#[test]
fn party_member_needs_heal_uses_find_heal_target() {
    let mut mock = BtTestWorld::new();
    // Party member handle 0x10 sitting at 30% HP.
    let wounded = MockUnit {
        is_alive: true,
        health: 30,
        max_health: 100,
        ..Default::default()
    };
    mock.group_snapshots.insert(0x10, wounded);

    let mut owned = TestCtxOwned::new();
    owned.snap.group_members[0] = 0x10;
    owned.snap.group_size = 1;
    owned.snap.self_.health = 100;
    owned.snap.self_.max_health = 100;

    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = 0x1;
    // 50% threshold catches the wounded member.
    assert_eq!(
        Bt::PartyMemberNeedsHeal(0.5).tick(&mut ctx),
        BtResult::Success
    );
    // 20% threshold does not.
    assert_eq!(
        Bt::PartyMemberNeedsHeal(0.2).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn find_heal_target_includes_the_wounded_pet() {
    let mut mock = BtTestWorld::new();
    // The bot's pet (handle 0x20) sitting at 25% HP.
    mock.pet_handle = 0x20;
    mock.group_snapshots.insert(
        0x20,
        MockUnit {
            is_alive: true,
            health: 25,
            max_health: 100,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.health = 100;
    owned.snap.self_.max_health = 100;

    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = 0x1;
    // The injured pet is picked over the full-HP bot at a 50% threshold.
    assert_eq!(
        crate::combat::targeting::find_heal_target(&ctx, 0.5),
        Some(0x20)
    );
}

// ── Party buffs reach group members' pets (upstream `FindPartyMember` checks GetPet) ──

/// `BtTestWorld::has_aura` is always false, so every unit "needs" every buff; the mana-only gate
/// is the discriminator that lets a pet be reached (the player member is skipped first).
fn mana_buff() -> GroupBuff {
    GroupBuff::on_party_aura(SpellId(1234), &[SpellId(1234)]).mana_only()
}

/// A level-34 druid knows Mark of the Wild rank 4, not the rank-7 spell the druid buff list names:
/// the buff goes out at rank 4 (the spellbook refuses an unlearned rank, which left every leveling
/// bot buffing nobody). When the cast on the first member is refused, the next one who needs it
/// gets it in the same poll.
#[test]
fn a_party_buff_goes_out_at_the_highest_learned_rank_and_skips_a_refused_member() {
    const RANK_7: SpellId = SpellId(9885);
    const RANK_4: SpellId = SpellId(5234);
    let mut mock = BtTestWorld::new();
    mock.known_rank = Some(RANK_4);
    // The bot itself (handle 0) cannot be buffed this poll; the alive member (5) can.
    mock.refuse_casts_on = vec![0];
    mock.group_snapshots.insert(
        5,
        MockUnit {
            is_alive: true,
            ..Default::default()
        },
    );
    let mut owned = TestCtxOwned::new();
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        let buffs = [GroupBuff::on_party(RANK_7, &[RANK_7, RANK_4])];
        assert_eq!(tick_buff(&mut ctx, &buffs), BtResult::Success);
    }
    assert_eq!(mock.casts, vec![(RANK_4, 5)]);
}

#[test]
fn party_buff_ignores_a_dead_member() {
    // Tank buff ignores a dead warrior tank.
    let mut mock_tank = BtTestWorld::new();
    mock_tank.group_snapshots.insert(
        5,
        MockUnit {
            class_id: 1,
            is_alive: false,
            ..Default::default()
        },
    );
    let mut owned_tank = TestCtxOwned::new();
    owned_tank.snap.group_members[0] = 5;
    owned_tank.snap.group_size = 1;
    let mut ctx_tank = ctx_with_iface(&mut owned_tank, &mut mock_tank);
    let thorns = GroupBuff::on_tank(SpellId(9910), &[SpellId(9910)]);
    assert_eq!(find_buff_target(&mut ctx_tank, &thorns), None);

    // AnyMember mana buff skips non-mana self and ignores a dead mana-using member.
    let mut mock = BtTestWorld::new();
    mock.group_snapshots.insert(
        5,
        MockUnit {
            is_alive: false,
            power_type: 0,
            ..Default::default()
        },
    );
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.power_type = 1;
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(find_buff_target(&mut ctx, &mana_buff()), None);
}

#[test]
fn priest_holds_party_buffs_while_a_dead_member_awaits_rez() {
    const FORT: SpellId = SpellId(1243);
    let mut mock = BtTestWorld::new();
    mock.dead_member = Some(0x7777);
    mock.unit_distance = 12.0;
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.in_combat = false;
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        ctx.class = PlayerClass::Priest;
        let buffs = [GroupBuff::on_party(FORT, &[FORT])];
        assert_eq!(tick_buff(&mut ctx, &buffs), BtResult::Failure);
    }
    assert!(mock.casts.is_empty());
}

/// The reported bug: a druid grouped with a warrior never put Thorns on the warrior. The host's
/// fallback tank is the first tank-CAPABLE class with the bot first, so the druid found itself
/// (already wearing its own Thorns) and stopped there. The warrior is the tank.
#[test]
fn a_druid_puts_thorns_on_the_warrior_not_on_itself() {
    let mut mock = BtTestWorld::new();
    // What the live host answers for a druid bot: the druid itself.
    mock.tank = Some(0);
    mock.group_snapshots.insert(
        5,
        MockUnit {
            class_id: 1, // Warrior
            is_alive: true,
            ..Default::default()
        },
    );
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 11; // Druid, playing DPS
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    let thorns = GroupBuff::on_tank(SpellId(9910), &[SpellId(9910)]);
    assert_eq!(find_buff_target(&mut ctx, &thorns), Some(5));
}

/// With no one who tanks in the group (a rogue), a DPS druid has no tank to put Thorns on.
#[test]
fn a_tank_buff_finds_no_tank_among_rogues() {
    let mut mock = BtTestWorld::new();
    mock.tank = Some(0);
    mock.group_snapshots.insert(
        5,
        MockUnit {
            class_id: 4, // Rogue
            is_alive: true,
            ..Default::default()
        },
    );
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.class_id = 11;
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    let thorns = GroupBuff::on_tank(SpellId(9910), &[SpellId(9910)]);
    assert_eq!(find_buff_target(&mut ctx, &thorns), None);
}

#[test]
fn party_buff_targets_self_first() {
    // A plain (non-mana) party buff: the bot itself lacks it, so it wins before any member.
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    let buff = GroupBuff::on_party(SpellId(1234), &[SpellId(1234)]);
    assert_eq!(find_buff_target(&mut ctx, &buff), Some(0));
}

#[test]
fn mana_party_buff_skips_a_non_mana_member_and_targets_its_mana_pet() {
    // Self and the member are non-mana (Energy) → both skipped for an Intellect/Spirit buff.
    // The member's pet is a mana user (a warlock pet) → it receives the buff.
    let mut mock = BtTestWorld::new();
    mock.member_pets.insert(5, 6);
    mock.group_snapshots.insert(
        5,
        MockUnit {
            power_type: 3, // Energy
            is_alive: true,
            ..Default::default()
        },
    );
    mock.group_snapshots.insert(
        6,
        MockUnit {
            power_type: 0, // Mana
            is_alive: true,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.power_type = 3; // bot is Energy too → self skipped
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(find_buff_target(&mut ctx, &mana_buff()), Some(6));
}

#[test]
fn mana_party_buff_skips_a_focus_pet() {
    // A Focus hunter pet must NOT be offered Intellect/Spirit — nothing to buff → None.
    let mut mock = BtTestWorld::new();
    mock.member_pets.insert(5, 6);
    mock.group_snapshots.insert(
        5,
        MockUnit {
            power_type: 3, // Energy member, skipped
            is_alive: true,
            ..Default::default()
        },
    );
    mock.group_snapshots.insert(
        6,
        MockUnit {
            power_type: 2, // Focus pet, skipped by the mana gate
            is_alive: true,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.power_type = 3; // self skipped
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(find_buff_target(&mut ctx, &mana_buff()), None);
}

#[test]
fn party_buff_ignores_a_dead_member_pet() {
    // A non-mana buff with a non-mana self+member: self (Mana via default) actually takes it
    // first, so force self and member to already-satisfied via the mana gate, leaving only a
    // dead pet — which must be ignored.
    let mut mock = BtTestWorld::new();
    mock.member_pets.insert(5, 6);
    mock.group_snapshots.insert(
        5,
        MockUnit {
            power_type: 3,
            is_alive: true,
            ..Default::default()
        },
    );
    mock.group_snapshots.insert(
        6,
        MockUnit {
            power_type: 0, // would qualify, but it's dead
            is_alive: false,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.power_type = 3;
    owned.snap.group_members[0] = 5;
    owned.snap.group_size = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(find_buff_target(&mut ctx, &mana_buff()), None);
}

// ── conserve mana — suppress self-buffs (upstream ConserveManaMultiplier) ──

/// Non-zero handle so the `current_target == self` guard is reachable (a `0` handle reads as
/// "no target"). Its `MockUnit` lives in `group_snapshots`.
const CONSERVE_BOT: UnitHandle = 0x10;

/// A mana-using bot at `mana`% (max 100), full health, optionally targeting itself — the unit
/// state the conserve-mana self-buff gate reads.
fn conserving_bot(mana: u32, targets_self: bool) -> MockUnit {
    MockUnit {
        power_type: 0, // POWER_MANA
        health: 100,
        max_health: 100, // full HP → not a health emergency
        mana,
        max_mana: 100,
        current_target: if targets_self { CONSERVE_BOT } else { 0 },
        is_alive: true,
        ..Default::default()
    }
}

/// Build a `find_buff_target` context for the conserve-mana bot with `conserve mana` optionally
/// enabled. Returns `Some(CONSERVE_BOT)` from a self-buff unless the gate suppresses it.
fn self_buff_target(mana: u32, targets_self: bool, conserve: bool) -> Option<u64> {
    use crate::bot::settings::BotStateKind;
    let mut mock = BtTestWorld::new();
    mock.group_snapshots
        .insert(CONSERVE_BOT, conserving_bot(mana, targets_self));
    let mut owned = TestCtxOwned::new();
    if conserve {
        // `conserve mana` is a combat strategy (InitCombatMultipliers); any slot satisfies the
        // cross-state `has_any` gate.
        owned
            .settings
            .strategies
            .set(BotStateKind::Combat, StrategyFlags::CONSERVE_MANA);
    }
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = CONSERVE_BOT;
    let buff = GroupBuff::on_self(SpellId(1234), &[SpellId(1234)]);
    find_buff_target(&mut ctx, &buff)
}

#[test]
fn conserve_mana_suppresses_a_self_buff_when_conserving() {
    // Strategy on, mana user at 10% (< mediumMana 40%), full HP, targeting itself → the
    // self-buff is suppressed (upstream multiplier returns 0.0).
    assert_eq!(self_buff_target(10, true, true), None);
}

#[test]
fn conserve_mana_leaves_self_buff_when_strategy_off() {
    // Same low-mana, self-targeting state but the `conserve mana` strategy is off (the default
    // for random bots) → the bot still buffs itself.
    assert_eq!(self_buff_target(10, true, false), Some(CONSERVE_BOT));
}

#[test]
fn conserve_mana_does_not_suppress_when_not_targeting_self() {
    // Faithful upstream target guard: a self-buff's target is the bot, so `GetTarget() ==
    // current target` only holds when the bot targets itself. Targeting something else → buff.
    assert_eq!(self_buff_target(10, false, true), Some(CONSERVE_BOT));
}

#[test]
fn conserve_mana_does_not_suppress_above_medium_mana() {
    // At 50% mana (≥ mediumMana 40%) the bot is not conserving, so the self-buff goes out.
    assert_eq!(self_buff_target(50, true, true), Some(CONSERVE_BOT));
}

// ── say barks (upstream SayStrategy) ─────────────────────────────────────

#[test]
fn say_bark_critical_health_fails_at_full_health() {
    // Default mock: full HP (max_health 0 → 100%), so the critical-health trigger is inactive
    // and the leaf Fails (the wrapping throttle must not arm).
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::SayBark(crate::say::SayBark::CriticalHealth).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn say_bark_low_mana_fails_for_a_non_mana_user() {
    // A rage user (power_type 1) never barks "low mana" even at 0 mana — upstream `LowManaTrigger`
    // gates on `has mana`.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.power_type = 1; // rage
    assert_eq!(
        Bt::SayBark(crate::say::SayBark::LowMana).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn say_bark_aoe_speaks_with_three_attackers() {
    // Three attackers meets `RangedMediumAoeTrigger`'s threshold → the bot barks (Success) — on
    // the 75% of rolls `ai_playerbot_texts_chance` (`aoe` = 75) lets through, so across a spread
    // of ticks it both speaks and, sometimes, holds its tongue.
    let mut owned = TestCtxOwned::new();
    owned.snap.human_player_nearby = true;
    owned.attackers = vec![1, 2, 3];
    let results: Vec<BtResult> = (0..64u64)
        .map(|t| {
            owned.time_ms = 10_000 + t * 977;
            Bt::SayBark(crate::say::SayBark::Aoe).tick(&mut owned.ctx())
        })
        .collect();
    let spoke = results.iter().filter(|r| **r == BtResult::Success).count();
    assert!(spoke > 32, "spoke {spoke}/64");
    assert!(spoke < 64, "the 75% chance row never silenced a bark");
}

#[test]
fn say_bark_aoe_fails_below_threshold() {
    // Two attackers is below the medium-aoe threshold → no bark.
    let mut owned = TestCtxOwned::new();
    owned.attackers = vec![1, 2];
    assert_eq!(
        Bt::SayBark(crate::say::SayBark::Aoe).tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

// ── tell target (upstream TellTargetStrategy) ────────────────────────────

#[test]
fn tell_target_is_inert_without_a_master() {
    // An autonomous bot (no master) reports to nobody — upstream `requester = GetMaster()` is
    // null, so the whisper no-ops. Here: Failure even with a fresh target.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 0x55;
    assert_eq!(Bt::TellTarget.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn tell_target_reports_on_a_target_change() {
    use crate::engine::blackboard::Key;
    // Master set + a target not yet reported → the bot whispers and records the target.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 0x55;
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(0xAA);
    assert_eq!(Bt::TellTarget.tick(&mut ctx), BtResult::Success);
    assert_eq!(
        ctx.blackboard.get_handle(Key::TellTargetReported),
        Some(0x55)
    );
}

#[test]
fn tell_target_is_silent_without_a_change() {
    use crate::engine::blackboard::{Key, Value};
    // The current target was already reported (the upstream "old target") → no repeat whisper.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 0x55;
    owned
        .blackboard
        .set(Key::TellTargetReported, Value::Handle(0x55));
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(0xAA);
    assert_eq!(Bt::TellTarget.tick(&mut ctx), BtResult::Failure);
}

// ── mount special animation (upstream MountAnimAction) ───────────────────

#[test]
fn mount_anim_fails_when_not_mounted() {
    // Default mock: not mounted → upstream `isUseful` (mounted && !moving) is false.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::MountAnim.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn mount_anim_fails_while_moving() {
    // Mounted but moving — a real player only plays the special anim while idle.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.is_mounted = true;
    owned.snap.self_.is_moving = true;
    assert_eq!(Bt::MountAnim.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn mount_anim_plays_when_mounted_and_still() {
    // Mounted and standing still → the special animation is relayed.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.is_mounted = true;
    owned.snap.self_.is_moving = false;
    assert_eq!(Bt::MountAnim.tick(&mut owned.ctx()), BtResult::Success);
}

// ── PvP — attack a nearby enemy player (the `pvp` strategy) ──────────────

fn enemy_player(health: u32) -> MockUnit {
    MockUnit {
        is_alive: true,
        health,
        max_health: 100,
        ..Default::default()
    }
}

#[test]
fn enemy_player_near_true_when_an_alive_enemy_player_is_in_range() {
    let mut mock = BtTestWorld::new();
    mock.nearby_hostiles = vec![5];
    mock.player_handles.insert(5);
    mock.group_snapshots.insert(5, enemy_player(80));
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::EnemyPlayerNear.tick(&mut ctx), BtResult::Success);
}

#[test]
fn enemy_player_near_false_when_only_mobs_are_nearby() {
    let mut mock = BtTestWorld::new();
    // Hostile, but not a player (`unit_kind` stays 0) → not an enemy player.
    mock.nearby_hostiles = vec![5];
    mock.group_snapshots.insert(5, enemy_player(80));
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::EnemyPlayerNear.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn attack_enemy_player_ranged_picks_the_lowest_hp() {
    let mut mock = BtTestWorld::new();
    mock.nearby_hostiles = vec![5, 6];
    mock.player_handles.insert(5);
    mock.player_handles.insert(6);
    mock.group_snapshots.insert(5, enemy_player(80));
    mock.group_snapshots.insert(6, enemy_player(20)); // weakest
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Mage; // ranged → lowest-HP scoring
    assert_eq!(Bt::AttackEnemyPlayer.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.current_target(), Some(6));
}

#[test]
fn attack_enemy_player_prefers_the_duel_opponent() {
    let mut mock = BtTestWorld::new();
    // A nearby enemy player AND a live-duel opponent — the opponent wins even though it is
    // same-faction (and so never appears in the hostile scan).
    mock.nearby_hostiles = vec![5];
    mock.player_handles.insert(5);
    mock.group_snapshots.insert(5, enemy_player(10));
    mock.duel_opponent = 9;
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AttackEnemyPlayer.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.current_target(), Some(9));
}

#[test]
fn has_buff_potion_available_reads_find_potion() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::HasBuffPotionAvailable.tick(&mut ctx), BtResult::Failure);
    }
    mock.buff_potion_id = 13452; // Elixir of the Mongoose
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::HasBuffPotionAvailable.tick(&mut ctx), BtResult::Success);
}

#[test]
fn potion_cooldown_ready_reads_flag() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    // Default = true.
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::PotionCooldownReady.tick(&mut ctx), BtResult::Success);
    }
    mock.potion_cd_ready = false;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::PotionCooldownReady.tick(&mut ctx), BtResult::Failure);
}

// ── 11d: PvP / duel / reputation ────────────────────────────────────

#[test]
fn pvp_flagged_reads_interface() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::PvpFlagged.tick(&mut ctx), BtResult::Failure);
    }
    mock.pvp_flagged = true;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::PvpFlagged.tick(&mut ctx), BtResult::Success);
}

#[test]
fn duel_state_splits_requested_and_in_progress() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    // State 0 — neither gate fires.
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::DuelRequested.tick(&mut ctx), BtResult::Failure);
        assert_eq!(Bt::InDuel.tick(&mut ctx), BtResult::Failure);
    }
    // State 1 — only `DuelRequested` fires.
    mock.duel_state = 1;
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(Bt::DuelRequested.tick(&mut ctx), BtResult::Success);
        assert_eq!(Bt::InDuel.tick(&mut ctx), BtResult::Failure);
    }
    // State 2 — only `InDuel` fires.
    mock.duel_state = 2;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::DuelRequested.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::InDuel.tick(&mut ctx), BtResult::Success);
}

#[test]
fn rep_with_faction_below_uses_strict_less_than() {
    let mut mock = BtTestWorld::new();
    // Faction 76 (Orgrimmar) at Friendly (4).
    mock.rep_ranks.insert(76, ReputationRank::Friendly.raw());
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    // Below Honored (5) → Friendly is strictly less → Success.
    assert_eq!(
        Bt::RepWithFactionBelow(76, ReputationRank::Honored).tick(&mut ctx),
        BtResult::Success
    );
    // Below Friendly (4) → Friendly is not strictly less → Failure.
    assert_eq!(
        Bt::RepWithFactionBelow(76, ReputationRank::Friendly).tick(&mut ctx),
        BtResult::Failure
    );
    // Below Exalted (7) → still Success.
    assert_eq!(
        Bt::RepWithFactionBelow(76, ReputationRank::Exalted).tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn rep_with_faction_below_defaults_unknown_faction_to_neutral() {
    // No entry in rep_ranks → mock returns 3 (neutral). A query
    // `< Friendly(4)` succeeds; a query `< Neutral(3)` fails.
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::RepWithFactionBelow(999, ReputationRank::Friendly).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::RepWithFactionBelow(999, ReputationRank::Neutral).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn reputation_rank_enum_matches_server_layout() {
    assert_eq!(ReputationRank::Hated.raw(), 0);
    assert_eq!(ReputationRank::Hostile.raw(), 1);
    assert_eq!(ReputationRank::Unfriendly.raw(), 2);
    assert_eq!(ReputationRank::Neutral.raw(), 3);
    assert_eq!(ReputationRank::Friendly.raw(), 4);
    assert_eq!(ReputationRank::Honored.raw(), 5);
    assert_eq!(ReputationRank::Revered.raw(), 6);
    assert_eq!(ReputationRank::Exalted.raw(), 7);
}

// ── 11e: quest / recipe / item ──────────────────────────────────────

#[test]
fn item_in_bags_count_honours_threshold() {
    let mut mock = BtTestWorld::new();
    mock.item_counts.insert(6265, 3); // soul shards
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(
        Bt::ItemInBagsCount(ItemId(6265), 0).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::ItemInBagsCount(ItemId(6265), 3).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::ItemInBagsCount(ItemId(6265), 4).tick(&mut ctx),
        BtResult::Failure
    );
    // Unknown item id → count 0.
    assert_eq!(
        Bt::ItemInBagsCount(ItemId(9999), 1).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn has_recipe_forwards_to_knows_spell() {
    let mut mock = BtTestWorld::new();
    mock.known_spells.insert(2366); // Herbalism
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(
        Bt::HasRecipe(SpellId(2366)).tick(&mut ctx),
        BtResult::Success
    );
    assert_eq!(
        Bt::HasRecipe(SpellId(2575)).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn quest_in_log_active_matches_any_entry() {
    use playerbot_world::BotQuestInfo;
    let mut mock = BtTestWorld::new();
    mock.quest_log.push(BotQuestInfo {
        quest_id: 42,
        complete: false,
    });
    mock.quest_log.push(BotQuestInfo {
        quest_id: 77,
        complete: true,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(Bt::QuestInLogActive(42).tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::QuestInLogActive(77).tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::QuestInLogActive(99).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn quest_in_log_complete_requires_complete_flag() {
    use playerbot_world::BotQuestInfo;
    let mut mock = BtTestWorld::new();
    mock.quest_log.push(BotQuestInfo {
        quest_id: 42,
        complete: false,
    });
    mock.quest_log.push(BotQuestInfo {
        quest_id: 77,
        complete: true,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    // 42 is in the log but not complete.
    assert_eq!(Bt::QuestInLogComplete(42).tick(&mut ctx), BtResult::Failure);
    // 77 is complete.
    assert_eq!(Bt::QuestInLogComplete(77).tick(&mut ctx), BtResult::Success);
    // 99 isn't in the log at all.
    assert_eq!(Bt::QuestInLogComplete(99).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn quest_in_log_empty_log_is_failure() {
    let mut mock = BtTestWorld::new(); // empty quest_log
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::QuestInLogActive(1).tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::QuestInLogComplete(1).tick(&mut ctx), BtResult::Failure);
}

// ── 11f: generic movement / positioning ─────────────────────────────

#[test]
fn kite_from_target_fails_without_target() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new(); // current_target stays 0
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::KiteFromTarget(5.0).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn kite_from_target_fails_when_already_out_of_range() {
    let mut mock = BtTestWorld {
        unit_distance: 20.0,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::KiteFromTarget(10.0).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn kite_from_target_runs_when_in_range() {
    // Target at (0,0,0); bot at (3,4,0) → 5 yards away. Kite
    // distance 10 → bot is inside, must move.
    let mut mock = BtTestWorld::new();
    mock.unit_distance = 5.0;
    mock.target_unit.pos.x = 0.0;
    mock.target_unit.pos.y = 0.0;
    mock.target_unit.pos.z = 0.0;
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    owned.snap.self_.pos.x = 3.0;
    owned.snap.self_.pos.y = 4.0;
    owned.snap.self_.pos.z = 0.0;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::KiteFromTarget(10.0).tick(&mut ctx), BtResult::Running);
}

#[test]
fn kite_from_target_fails_when_on_top_of_target() {
    let mut mock = BtTestWorld::new();
    mock.unit_distance = 0.0;
    // target & bot positions default to 0,0,0 — no kite direction.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::KiteFromTarget(10.0).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn close_to_target_runs_when_out_of_range() {
    let mut mock = BtTestWorld {
        unit_distance: 20.0,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Running);
}

#[test]
fn close_to_target_fails_when_in_range() {
    let mut mock = BtTestWorld {
        unit_distance: 3.0,
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn close_to_target_fails_without_target() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new(); // current_target stays 0
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Failure);
}

/// A ranged `CloseToTarget(30)` must walk a caster to its casting range and stop there. The
/// native front chase used to drop `dist` and install a melee-contact `MoveChase`, running
/// every caster and hunter onto the mob; the mock now models the native mover, so a contact
/// chase here (a [`MockEvent::Chase`]) is exactly that bug.
#[test]
fn a_ranged_close_to_target_walks_to_range_instead_of_melee_contact() {
    // Arrange: target at the origin, the bot 40 yards east of it.
    const TARGET: UnitHandle = 7;
    let mut mock = MockWorld::builder()
        .unit(TARGET, MockUnit::default())
        .unit_distance(TARGET, 40.0)
        .build();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = TARGET;
    owned.snap.self_.pos.x = 40.0;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    // Act
    let result = Bt::CloseToTarget(30.0).tick(&mut ctx);

    // Assert: one walk to 29.5 yards out on the bot's bearing, and no contact chase.
    assert_eq!(result, BtResult::Running);
    let events = mock.events();
    assert!(
        !events.contains(&MockEvent::Chase(TARGET)),
        "ranged approach chased to melee contact: {events:?}"
    );
    let moved = events.iter().find_map(|event| match *event {
        MockEvent::MoveTo { x, y, .. } => Some((x, y)),
        _ => None,
    });
    let (x, y) = moved.expect("a ranged approach walks to its stop point");
    assert!(
        (x - 29.5).abs() < 1e-3 && y.abs() < 1e-3,
        "stop point ({x}, {y})"
    );
    assert_eq!(
        owned.blackboard.get_handle(Key::RangeApproachTarget),
        Some(TARGET)
    );
}

/// Once the target is inside the requested range, a ranged approach the leaf launched is
/// stopped — the walk runs to a fixed point, so a mob that closed the gap itself would
/// otherwise carry the caster on into melee.
#[test]
fn close_to_target_stops_its_ranged_approach_once_in_range() {
    // Arrange: an approach toward TARGET is in flight and the target is now 22 yards away.
    const TARGET: UnitHandle = 7;
    let mut mock = MockWorld::builder()
        .unit(TARGET, MockUnit::default())
        .unit_distance(TARGET, 22.0)
        .build();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = TARGET;
    owned.snap.self_.is_moving = true;
    owned
        .blackboard
        .set(Key::RangeApproachTarget, Value::Handle(TARGET));
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    // Act
    let result = Bt::CloseToTarget(30.0).tick(&mut ctx);

    // Assert: in range (Failure → the caller plants and casts), and the walk is halted.
    assert_eq!(result, BtResult::Failure);
    assert_eq!(mock.events(), vec![MockEvent::StopMoving]);
    assert_eq!(owned.blackboard.get_handle(Key::RangeApproachTarget), None);
}

/// A melee `CloseToTarget(5)` stays a contact pursuit.
#[test]
fn a_melee_close_to_target_is_a_contact_chase() {
    const TARGET: UnitHandle = 7;
    let mut mock = MockWorld::builder()
        .unit(TARGET, MockUnit::default())
        .unit_distance(TARGET, 20.0)
        .build();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = TARGET;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Running);
    assert!(mock.events().contains(&MockEvent::Chase(TARGET)));
    assert_eq!(owned.blackboard.get_handle(Key::RangeApproachTarget), None);
}

/// An off-GCD spell (no `StartRecoveryTime`, e.g. an on-next-swing ability or a racial) must not
/// arm the local GCD: the bot's next ability the same tick still fires. The cache used to arm a
/// flat 1.5 s on every cast, so Heroic Strike locked a warrior out of everything else.
#[test]
fn an_off_gcd_cast_leaves_the_next_ability_free_to_fire() {
    const OFF_GCD: SpellId = SpellId(90_020);
    const NEXT: SpellId = SpellId(90_021);
    const TARGET: UnitHandle = 7;
    let mut mock = MockWorld::builder()
        .knows_spell(OFF_GCD.0)
        .knows_spell(NEXT.0)
        .spell_gcd(OFF_GCD.0, 0)
        .unit(TARGET, MockUnit::default())
        .build();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(cast(&mut ctx, OFF_GCD, TARGET), BtResult::Success);
    assert_eq!(
        cast(&mut ctx, NEXT, TARGET),
        BtResult::Success,
        "an off-GCD cast must not lock the rotation"
    );
}

/// A GCD armed by a cast the live map then refused never really started: it must not hold the
/// rest of the rotation, which can run the very next tick.
#[test]
fn a_gcd_armed_by_a_refused_cast_is_released() {
    const REFUSED: SpellId = SpellId(90_022);
    const NEXT: SpellId = SpellId(90_023);
    const TARGET: UnitHandle = 7;
    let mut mock = MockWorld::builder()
        .knows_spell(REFUSED.0)
        .knows_spell(NEXT.0)
        .cast_refused(REFUSED.0)
        .unit(TARGET, MockUnit::default())
        .build();
    let mut owned = TestCtxOwned::new();
    owned.timers.on_spell_cast(REFUSED, 1_500, owned.time_ms);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(
        cast(&mut ctx, REFUSED, TARGET),
        BtResult::Failure,
        "the refused spell is held off"
    );
    assert_eq!(
        cast(&mut ctx, NEXT, TARGET),
        BtResult::Success,
        "the next ability runs instead of waiting out a GCD that never started"
    );
}

#[test]
fn wait_style_holds_for_an_approaching_moving_enemy() {
    // `move style wait` + a moving enemy in the bot's frontal arc (default `bot_is_behind`
    // false) beyond TooCloseDistance → hold position (Failure, no chase).
    let mut mock = BtTestWorld {
        unit_distance: 20.0,
        target_unit: MockUnit {
            is_moving: true,
            ..MockUnit::default()
        },
        ..BtTestWorld::new()
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    owned.settings.move_style_wait = true;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Failure);
}

#[test]
fn wait_style_still_chases_a_stationary_enemy() {
    // Wait only holds for a *moving* enemy; a stationary one is still chased (Running).
    let mut mock = BtTestWorld {
        unit_distance: 20.0,
        ..BtTestWorld::new() // target_unit defaults to not moving
    };
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    owned.settings.move_style_wait = true;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::CloseToTarget(5.0).tick(&mut ctx), BtResult::Running);
}

// ── 11g: RTI / CC targeting ─────────────────────────────────────────

/// The policy seeds `focus_target` every combat tick (its defend / assist pick), so a focus arm
/// at the top of `targeting_subtree` won every tick and the raid marks beneath it never ran. A
/// skull must outrank the policy's pick; only an explicit order outranks the skull.
#[test]
fn a_raid_mark_outranks_the_policy_focus_but_not_an_order() {
    const POLICY_PICK: UnitHandle = 0x10;
    const SKULL: UnitHandle = 0xD00D;
    let pick = |commanded: bool| {
        let mut mock = BtTestWorld::new();
        mock.raid_icon_units.insert(8, SKULL);
        let mut owned = TestCtxOwned::new();
        owned.settings.focus_target = Some(POLICY_PICK);
        owned.settings.focus_commanded = commanded;
        let tree = crate::behaviours::combat_pipeline::acquire_target::targeting_subtree();
        let mut ctx = ctx_with_iface(&mut owned, &mut mock);
        assert_eq!(tree.tick(&mut ctx), BtResult::Success);
        ctx.pending_target.get()
    };
    assert_eq!(
        pick(false),
        Some(SKULL),
        "the skull beats the policy's pick"
    );
    assert_eq!(pick(true), Some(POLICY_PICK), "an order beats the skull");
}

#[test]
fn attack_rti_priority_prefers_preferred_icon() {
    // Icons are 1..=8 (star..skull) end to end — the same numbering `parse_rti` stores and
    // `RTI_KILL_ORDER` walks. A bot preferring the diamond takes the diamond, even though the
    // kill order would otherwise reach for the skull first.
    let mut mock = BtTestWorld::new();
    mock.raid_icon_units.insert(3, 0x1111); // diamond
    mock.raid_icon_units.insert(8, 0x2222); // skull
    let mut owned = TestCtxOwned::new();
    owned.settings.preferred_rti_icon = Some(3);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.pending_target.get(), Some(0x1111));
}

#[test]
fn attack_rti_priority_walks_canonical_kill_order() {
    // No preferred icon — should walk skull → cross → square → ...
    // First marked mob wins. Here only cross (icon 7) is painted,
    // so the leaf must attack it even though skull (8) would be
    // higher priority.
    let mut mock = BtTestWorld::new();
    mock.raid_icon_units.insert(7, 0xCAFE); // cross
    let mut owned = TestCtxOwned::new();
    // preferred_rti_icon stays None.
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.pending_target.get(), Some(0xCAFE));
}

#[test]
fn attack_rti_priority_prefers_skull_over_lower_icons() {
    // Both skull (8) and star (1) are painted. Skull wins because
    // it sits at the top of the canonical kill order.
    let mut mock = BtTestWorld::new();
    mock.raid_icon_units.insert(8, 0xD00D);
    mock.raid_icon_units.insert(1, 0xFAC3);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.pending_target.get(), Some(0xD00D));
}

#[test]
fn attack_rti_priority_fails_when_no_marked_mob() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn cc_cast_on_rti_casts_on_icon_unit() {
    // The default CC mark is the moon (icon 5) — the conventional "sheep this one".
    let mut mock = BtTestWorld::new();
    mock.raid_icon_units
        .insert(crate::bot::settings::RTI_MOON, 7777);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::CcCastOnRti(SpellId(118)).tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn cc_cast_on_rti_fails_without_marked_unit() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::CcCastOnRti(SpellId(118)).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn cc_cast_on_nearest_picks_non_current_target() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    owned.nearby = vec![1, 2, 3]; // skip 1 (current), pick 2.
    // The add is fighting the party: it is in combat and on a group member.
    owned.snap.group_members[0] = 0x999;
    owned.snap.group_size = 1;
    mock.protect_unit.in_combat = true;
    mock.protect_unit.current_target = 0x999;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::CcCastOnNearest(SpellId(118)).tick(&mut ctx),
        BtResult::Success
    );
}

#[test]
fn cc_cast_on_nearest_fails_when_only_current_target_nearby() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 1;
    owned.nearby = vec![1];
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::CcCastOnNearest(SpellId(118)).tick(&mut ctx),
        BtResult::Failure
    );
}

#[test]
fn pet_attack_commands_pet_on_current_target() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 7;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::PetAttack.tick(&mut ctx), BtResult::Success);
}

#[test]
fn pet_attack_fails_without_target() {
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.current_target = 0;
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::PetAttack.tick(&mut ctx), BtResult::Failure);
}

// Helper: set a travel destination on the test blackboard.
fn set_taxi_dest(owned: &mut TestCtxOwned, x: f32, y: f32) {
    use crate::engine::blackboard::{Key, Value};
    owned
        .blackboard
        .set(Key::TravelDest, Value::Vec3(x, y, 0.0));
}

#[test]
fn take_taxi_skips_near_destination() {
    let fm = playerbot_world::BotPosition {
        x: 3.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new().with_taxi(Some(fm), true);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 100.0, 0.0); // < 600y → walking handles it
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn take_taxi_walks_to_flight_master_when_far() {
    let fm = playerbot_world::BotPosition {
        x: 50.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new().with_taxi(Some(fm), true);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0); // far → fly; not at master yet
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Running);
}

#[test]
fn take_taxi_takes_off_at_flight_master() {
    let fm = playerbot_world::BotPosition {
        x: 3.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new().with_taxi(Some(fm), true);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0); // far + standing at master → fly
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Success);
}

#[test]
fn take_taxi_teleport_hops_when_flight_master_is_unreachable() {
    // PlayerBots-faithful fallback: a wilderness bot whose nearest flight master is beyond the walkable
    // mesh cannot walk to the taxi OR fake a walk it can't complete — so it teleport-hops a bounded
    // chunk toward the (same-continent) destination instead of idling forever. Nobody is watching,
    // so it blinks; the hop is capped at the ~150y `reactDistance`.
    let fm = playerbot_world::BotPosition {
        x: 5000.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new().with_taxi(Some(fm), true);
    iface.with_state(|s| s.can_reach_default = false); // the flight master is not pathfindable
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0); // far → would fly, but the master is unreachable
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Running);
    }
    let hops: Vec<f32> = iface
        .events()
        .iter()
        .filter_map(|e| match e {
            playerbot_world::MockEvent::Teleport { x, .. } => Some(*x),
            _ => None,
        })
        .collect();
    assert_eq!(hops.len(), 1, "expected exactly one teleport-hop: {hops:?}");
    // Hopped toward the dest (positive x) but only a ~150y chunk, not the whole 3000y gap.
    let first_hop = hops.first().copied().unwrap_or(f32::NAN);
    assert!(
        (first_hop - 150.0).abs() < 1.0,
        "the hop must be capped at ~150y toward the dest: {hops:?}"
    );
}

#[test]
fn take_taxi_teleport_hops_without_network() {
    let mut iface = MockWorld::new().with_taxi(None, false);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0); // far, no taxi network → teleport-hop toward the dest
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Running);
    }
    assert!(
        iface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::Teleport { .. })),
        "a stranded bot with no taxi network must teleport-hop toward the dest"
    );
}

#[test]
fn teleport_hop_is_suppressed_while_a_player_is_watching() {
    // PlayerBots gates the teleport on `!HasPlayerNearby`: a bot must not pop out in view of a real
    // player. With a human nearby the approach Fails so the Sel falls through to a smooth walk.
    let mut iface = MockWorld::new().with_taxi(None, false);
    let mut owned = TestCtxOwned::new();
    owned.snap.human_player_nearby = true; // a real player is watching
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0);
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Failure);
    }
    assert!(
        !iface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::Teleport { .. })),
        "no teleport may fire while a player is watching"
    );
}

#[test]
fn a_teleport_hop_never_lands_in_front_of_a_player() {
    // Nobody stands by the bot, but a player stands where the hop would land (150 y on): the bot
    // would pop up in front of them, so it walks instead — upstream's `HasPlayerNearby(movePosition)`.
    let mut iface = MockWorld::new().with_taxi(None, false);
    iface.with_state(|s| s.human_points = vec![(200.0, 0.0)]);
    let mut owned = TestCtxOwned::new();
    owned.snap.human_player_nearby = false;
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0);
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Failure);
    }
    assert!(
        !iface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::Teleport { .. })),
        "no teleport may land within a player's view"
    );
}

#[test]
fn teleport_hop_cooldown_paces_the_trip() {
    // Hops are spaced by run-time (`MoveDelay`): immediately after a hop the leaf holds (Running)
    // without teleporting again, so a teleport-travelling bot advances at a believable pace.
    let mut iface = MockWorld::new().with_taxi(None, false);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_taxi_dest(&mut owned, 3000.0, 0.0);
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        ctx.server_time_ms = 1_000;
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Running); // first hop
        // Same tick time: still on cooldown → holds, no second hop.
        assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Running);
    }
    let hops = iface
        .events()
        .iter()
        .filter(|e| matches!(e, playerbot_world::MockEvent::Teleport { .. }))
        .count();
    assert_eq!(hops, 1, "the cooldown must gate a second immediate hop");
}

// Helper: set a cross-continent destination map on the test blackboard.
fn set_dest_map(owned: &mut TestCtxOwned, map: u32) {
    use crate::engine::blackboard::{Key, Value};
    owned.blackboard.set(Key::TravelDestMap, Value::U32(map));
}

#[test]
fn cross_continent_skips_same_map() {
    let mut iface = MockWorld::new().with_cross_continent(4, None);
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 1,
    };
    set_dest_map(&mut owned, 1); // dest on the current continent → taxi/walk
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn cross_continent_walks_to_dock() {
    let dock = playerbot_world::BotPosition {
        x: 100.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new().with_cross_continent(4, Some(dock)); // walk-to-dock
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_dest_map(&mut owned, 1); // dest on a different continent
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Running);
}

#[test]
fn cross_continent_flies_to_a_far_dock() {
    // A boarding dock most of a continent away can't be walked (`find_path` caps ~1500y). The leaf
    // must reach it VIA TAXI — walk to the nearby flight master, then fly — not idle "walking to
    // dock" forever across the whole gap (a wilderness follower boarding the Orgrimmar zeppelin).
    // The corrected first step is a short walk to the flight master (~40y), never a walk toward
    // the ~3000y dock.
    let dock = playerbot_world::BotPosition {
        x: 3000.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let fm = playerbot_world::BotPosition {
        x: 40.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    let mut iface = MockWorld::new()
        .with_cross_continent(4, Some(dock)) // dock found, but ~3000y away
        .with_taxi(Some(fm), true); // a flight network is available
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_dest_map(&mut owned, 1);
    {
        let mut ctx = ctx_with_iface(&mut owned, &mut iface);
        assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Running);
    }
    // It walked to the nearby flight master (a short hop), and did NOT try to walk the ~3000y gap
    // straight to the dock.
    let move_targets: Vec<f32> = iface
        .events()
        .iter()
        .filter_map(|e| match e {
            playerbot_world::MockEvent::MoveTo { x, .. } => Some(*x),
            _ => None,
        })
        .collect();
    assert!(
        move_targets.iter().all(|&x| x < 100.0),
        "a far cross-continent dock must be reached via taxi, not by walking the whole gap: {move_targets:?}"
    );
    assert!(
        move_targets.iter().any(|&x| (x - 40.0).abs() < 1.0),
        "the bot should walk to the nearby flight master first: {move_targets:?}"
    );
}

#[test]
fn cross_continent_riding_is_running() {
    let mut iface = MockWorld::new().with_cross_continent(2, None); // riding
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_dest_map(&mut owned, 1);
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Running);
}

#[test]
fn escort_follows_active_escort_npc() {
    let mut iface = MockWorld::new().with_escort_npc(0xE5C0);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::EscortQuestNpc.tick(&mut ctx), BtResult::Running);
}

#[test]
fn escort_fails_without_active_escort() {
    let mut iface = MockWorld::new().with_escort_npc(0);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::EscortQuestNpc.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn broadcast_chatter_eventually_speaks() {
    // Each tick rolls a category and its per-broadcast chance, so a single tick may stay silent.
    // The always-enabled `something` category guarantees the bot speaks across a spread of ticks.
    // Chatter only goes out in a zone a human is in (D24): put one in the bot's zone.
    let zone = 55_201;
    crate::human_presence::publish_zones(5_201, &[zone]);
    let mut iface = MockWorld::new();
    let mut owned = TestCtxOwned::new();
    owned.snap.zone_id = zone;
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    let spoke = (0..512u64).any(|t| {
        ctx.server_time_ms = t.wrapping_mul(10_009);
        Bt::BroadcastChatter.tick(&mut ctx) == BtResult::Success
    });
    assert!(
        spoke,
        "a random bot should broadcast within many idle ticks"
    );
}

#[test]
fn greet_succeeds_when_a_player_is_greeted() {
    let mut iface = MockWorld::new().with_greet(true);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::GreetNearbyPlayer.tick(&mut ctx), BtResult::Success);
}

#[test]
fn cross_continent_no_route_fails() {
    let mut iface = MockWorld::new().with_cross_continent(0, None); // no transport route
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    set_dest_map(&mut owned, 1);
    let mut ctx = ctx_with_iface(&mut owned, &mut iface);
    assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Failure);
}

// ── 11h: consumables / racials / trinkets ─────────────────────────

#[test]
fn use_buff_potion_consumes_item() {
    let mut mock = BtTestWorld::new();
    mock.buff_potion_id = 13452; // Elixir of the Mongoose
    mock.potion_cd_ready = true;
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::UseBuffPotion.tick(&mut ctx), BtResult::Success);
    let log = mock.use_item_log.borrow();
    assert_eq!(log.as_slice(), &[13452]);
}

#[test]
fn use_buff_potion_fails_when_no_potion() {
    let mut mock = BtTestWorld::new(); // buff_potion_id = 0
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::UseBuffPotion.tick(&mut ctx), BtResult::Failure);
    assert!(mock.use_item_log.borrow().is_empty());
}

#[test]
fn use_buff_potion_fails_when_cooldown_active() {
    let mut mock = BtTestWorld::new();
    mock.buff_potion_id = 13452;
    mock.potion_cd_ready = false;
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::UseBuffPotion.tick(&mut ctx), BtResult::Failure);
    assert!(mock.use_item_log.borrow().is_empty());
}

#[test]
fn use_utility_potion_uses_category_1() {
    let mut mock = BtTestWorld::new();
    mock.utility_potion_id = 5634; // Free Action Potion
    mock.potion_cd_ready = true;
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::UseUtilityPotion.tick(&mut ctx), BtResult::Success);
    let log = mock.use_item_log.borrow();
    assert_eq!(log.as_slice(), &[5634]);
}

#[test]
fn use_racial_gates_on_knows_spell() {
    let mut mock = BtTestWorld::new();
    mock.known_spells.insert(20594); // Stoneform
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    // Bot knows Stoneform → cast succeeds.
    assert_eq!(
        Bt::UseRacial(SpellId(20594)).tick(&mut ctx),
        BtResult::Success
    );
    // Bot doesn't know Berserking → Failure.
    assert_eq!(
        Bt::UseRacial(SpellId(20554)).tick(&mut ctx),
        BtResult::Failure
    );
}

// ── Guild tasks ──────────────────────────────────────────────────────

#[test]
fn accept_trade_request_accepts_a_gold_gift_and_records_the_discount() {
    // A real player offers 5000 gold and nothing else → fair (delta = +5000) → accept and fold
    // the surplus into the trade-familiarity discount with that player.
    let mut mock = BtTestWorld::new();
    mock.pending_trade_offer = Some(playerbot_world::BotTradeOffer {
        trader: 42,
        trader_money: 5000,
        bot_money: 0,
        has_items: false,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Success);
    assert_eq!(
        mock.accept_trade_discount_log.borrow().as_slice(),
        &[(42, 5000)]
    );
}

#[test]
fn accept_trade_request_ignores_item_trades() {
    // The hire-discount reaction is gold-only; an item-bearing trade is left to other flows.
    let mut mock = BtTestWorld::new();
    mock.pending_trade_offer = Some(playerbot_world::BotTradeOffer {
        trader: 42,
        trader_money: 5000,
        bot_money: 0,
        has_items: true,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Failure);
    assert!(mock.accept_trade_discount_log.borrow().is_empty());
}

#[test]
fn accept_trade_request_accepts_any_trade_from_the_bots_master() {
    // The master hands the bot an item and asks for gold back: a stranger's trade like this is
    // left alone, the master's is accepted.
    let mut mock = BtTestWorld::new();
    mock.pending_trade_offer = Some(playerbot_world::BotTradeOffer {
        trader: 42,
        trader_money: 0,
        bot_money: 300,
        has_items: true,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.master_guid = Some(42);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Success);
    assert_eq!(
        mock.accept_trade_discount_log.borrow().as_slice(),
        &[(42, 0)]
    );
}

#[test]
fn accept_trade_request_rejects_a_short_gold_offer() {
    // The player offers less gold than the bot put up (delta < 0) → not fair → no accept.
    let mut mock = BtTestWorld::new();
    mock.pending_trade_offer = Some(playerbot_world::BotTradeOffer {
        trader: 42,
        trader_money: 1000,
        bot_money: 5000,
        has_items: false,
    });
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Failure);
    assert!(mock.accept_trade_discount_log.borrow().is_empty());
}

#[test]
fn bg_escort_flag_carrier_fails_without_a_carrier() {
    // No WSG flag carrier to escort/hunt → transparent, the bot goes for the flag instead.
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::BgEscortFlagCarrier.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn bg_move_to_node_fails_outside_arathi_basin() {
    // Default world selects no AB node → transparent to the rest of the BG tree.
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::BgMoveToNode.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn bg_move_to_node_commits_to_one_objective() {
    use crate::engine::blackboard::Key;
    // Two valid nodes; the bot picks one, commits it, and keeps it next tick rather than flapping.
    // (MockWorld's RNG returns the min, so the pick is node index 0 and the keep-roll always
    // passes.)
    let mut owned = TestCtxOwned::new();
    owned.interface =
        MockWorld::new().with_bg_valid_nodes(&[(0, 100.0, 0.0, 0.0), (1, 200.0, 0.0, 0.0)]);

    // Tick 1: commit to node 0 and head toward it.
    assert_eq!(Bt::BgMoveToNode.tick(&mut owned.ctx()), BtResult::Running);
    assert_eq!(owned.blackboard.get_u32(Key::BgObjectiveNode), Some(1));
    let first = owned
        .interface
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            MockEvent::MoveTo { x, .. } => Some(x),
            _ => None,
        })
        .expect("moves toward the committed node");
    assert!(
        (first - 100.0).abs() < 0.1,
        "heads to node 0, got x={first}"
    );

    // Tick 2: keep the same objective (no flapping to node 1).
    assert_eq!(Bt::BgMoveToNode.tick(&mut owned.ctx()), BtResult::Running);
    assert_eq!(owned.blackboard.get_u32(Key::BgObjectiveNode), Some(1));
}

#[test]
fn bg_move_to_av_objective_fails_without_an_objective() {
    // No AV endgame objective (default) → transparent, the bot falls through to the node rotation.
    let mut mock = BtTestWorld::new();
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(Bt::BgMoveToAvObjective.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn bg_move_to_av_objective_heads_to_the_objective() {
    // An AV endgame objective far from the bot → Running, moving toward it.
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new().with_av_endgame_target(300.0, 0.0, 0.0);
    assert_eq!(
        Bt::BgMoveToAvObjective.tick(&mut owned.ctx()),
        BtResult::Running
    );
    let moved_x = owned
        .interface
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            MockEvent::MoveTo { x, .. } => Some(x),
            _ => None,
        })
        .expect("moves toward the AV objective");
    assert!(
        (moved_x - 300.0).abs() < 0.1,
        "heads to the objective, got x={moved_x}"
    );
}

#[test]
fn chore_kind_roundtrips_and_weights_dwell_by_value() {
    // Every kind survives the u32 blackboard round-trip, and the dwell
    // times encode the value order the task wants: auction (top) lingers
    // longest, then bank, trainer, and the quick mailbox check. The
    // innkeeper is NOT a chore node — walking there drops bots under the inn.
    for kind in ChoreKind::ORDER {
        assert_eq!(ChoreKind::from_u32(kind.as_u32()), Some(kind));
    }
    assert_eq!(ChoreKind::from_u32(99), None);

    let dwell = |k: ChoreKind| k.dwell_ms();
    assert!(dwell(ChoreKind::Auction) > dwell(ChoreKind::Bank));
    assert!(dwell(ChoreKind::Bank) > dwell(ChoreKind::Vendor));
    assert!(dwell(ChoreKind::Vendor) > dwell(ChoreKind::Trainer));
    assert!(dwell(ChoreKind::Trainer) > dwell(ChoreKind::Repairer));
    assert!(dwell(ChoreKind::Repairer) > dwell(ChoreKind::FlightMaster));
    assert!(dwell(ChoreKind::FlightMaster) > dwell(ChoreKind::Mailbox));

    // ORDER is the pick priority: auction first, the flight master last; every kind once.
    assert_eq!(ChoreKind::ORDER.first(), Some(&ChoreKind::Auction));
    assert_eq!(ChoreKind::ORDER.last(), Some(&ChoreKind::FlightMaster));
    let mut ids: Vec<u32> = ChoreKind::ORDER.iter().map(|k| k.as_u32()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), ChoreKind::ORDER.len());

    // Each NPC chore maps to a distinct, non-zero NPC flag; the mailbox chore is a gameobject
    // station (no NPC flag) and is excluded from the NPC-flag lookup.
    assert!(ChoreKind::Mailbox.is_gameobject());
    let flags: Vec<u32> = ChoreKind::ORDER
        .iter()
        .filter(|k| !k.is_gameobject())
        .map(|k| k.npc_flag())
        .collect();
    assert!(flags.iter().all(|f| *f != 0));
    let mut sorted = flags.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        flags.len(),
        "chore NPC flags must be distinct"
    );
}

// ── 11j: world interaction / economy actions ────────────────────────

#[test]
fn world_interaction_actions_with_default_mock() {
    let mut owned = TestCtxOwned::new();
    let mut ctx = owned.ctx();
    // Actions that delegate to FFI and the mock returns false by default:
    assert_eq!(Bt::MailItem.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::CheckMail.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::BankDeposit.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::BankWithdraw.tick(&mut ctx), BtResult::Failure);
    // RpgTownChore: no town NPCs nearby (default mock returns none) → Failure,
    // so the rpg tree falls through to visit/wander out in the wild. This
    // transparent-when-not-in-town contract is what keeps the chore loop
    // from trapping a bot that has no town node in reach.
    assert_eq!(Bt::RpgTownChore.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::LootRoll.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AutoLootRoll.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::ShareQuest.tick(&mut ctx), BtResult::Failure);
    // UseQuestObject: mock use_nearby_quest_object returns false (default).
    assert_eq!(Bt::UseQuestObject.tick(&mut ctx), BtResult::Failure);
    // EscortQuestNpc: no active escort (default 0) → falls through.
    assert_eq!(Bt::EscortQuestNpc.tick(&mut ctx), BtResult::Failure);
    // BroadcastChatter: rolls a category + per-broadcast chance, so a single tick is
    // non-deterministic; the dedicated `broadcast_chatter_eventually_speaks` test covers it.
    let _ = Bt::BroadcastChatter.tick(&mut ctx);
    // GreetNearbyPlayer: mock bot_greet_nearby_player false (default).
    assert_eq!(Bt::GreetNearbyPlayer.tick(&mut ctx), BtResult::Failure);
    // TakeTaxi: no travel destination set → falls through to walking.
    assert_eq!(Bt::TakeTaxi.tick(&mut ctx), BtResult::Failure);
    // CrossContinentTravel: no destination map → falls through.
    assert_eq!(Bt::CrossContinentTravel.tick(&mut ctx), BtResult::Failure);
    // RandomEmote: silenced when no real human is nearby (default mock has human_player_nearby=false).
    assert_eq!(Bt::RandomEmote.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::LfgAccept.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AcceptBgInvite.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::CaptureFlag.tick(&mut ctx), BtResult::Failure);
}

// ── 11i: social / group actions ────────────────────────────────────

#[test]
fn social_actions_delegate_to_interface() {
    let mut mock = BtTestWorld::new();
    mock.results.insert(ActionResults::LEAVE_GROUP);
    mock.results.insert(ActionResults::ACCEPT_READY_CHECK);
    // A real player's pending gold gift → AcceptTradeRequest accepts it.
    mock.pending_trade_offer = Some(playerbot_world::BotTradeOffer {
        trader: 7,
        trader_money: 5000,
        bot_money: 0,
        has_items: false,
    });
    mock.results.insert(ActionResults::ACCEPT_DUEL);
    mock.results.insert(ActionResults::DECLINE_DUEL);
    mock.results.insert(ActionResults::ACCEPT_SUMMON);
    mock.results.insert(ActionResults::USE_MEETING_STONE);
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(Bt::LeaveGroup.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::AcceptReadyCheck.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::AcceptDuelRequest.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::DeclineDuelRequest.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::AcceptSummon.tick(&mut ctx), BtResult::Success);
    assert_eq!(Bt::UseMeetingStone.tick(&mut ctx), BtResult::Success);
}

#[test]
fn leave_far_away_afk_skips_when_bot_has_a_real_master() {
    // Arrange: leader is AFK and isUseful would pass, but the bot has a real player master, so the
    // LeaderIsAfkTrigger (!HasRealPlayerMaster) is closed.
    let mut owned = TestCtxOwned::new();
    let mut iface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: true,
        leader_level: 30,
        leader_guild_id: 0,
    });
    iface.with_state(|s| s.has_real_player_master = true);
    owned.interface = iface;
    owned.blackboard.set(BbKey::DeathCount, BbValue::U32(10));

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn leave_far_away_afk_skips_when_not_grouped() {
    // Arrange: no group → the facts seam returns None.
    let mut owned = TestCtxOwned::new();

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn leave_far_away_afk_skips_when_leader_not_afk() {
    // Arrange: grouped + isUseful would pass (death count high), but the leader is not AFK.
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: false,
        leader_level: 30,
        leader_guild_id: 0,
    });
    owned.blackboard.set(BbKey::DeathCount, BbValue::U32(10));

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn leave_far_away_afk_leaves_when_leader_afk_and_useful() {
    // Arrange: autonomous bot, leader AFK, all members safe, died too often (isUseful true).
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: true,
        leader_level: 30,
        leader_guild_id: 0,
    });
    owned.blackboard.set(BbKey::DeathCount, BbValue::U32(10));

    // Act / Assert: the group leave fires.
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Success
    );
    assert_eq!(owned.interface.last_event(), Some(MockEvent::LeaveGroup));
}

#[test]
fn leave_far_away_afk_stays_grouped_while_queued_for_a_battleground() {
    // Arrange: the same leave-worthy state, but the bot is waiting in a BG queue.
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new()
        .with_leave_far_away_facts(BotLeaveFarAwayFacts {
            all_members_safe: true,
            leader_is_afk: true,
            leader_level: 30,
            leader_guild_id: 0,
        })
        .with_in_battleground_queue(true);
    owned.blackboard.set(BbKey::DeathCount, BbValue::U32(10));

    // Act / Assert: upstream `InBattlegroundQueue() → isUseful false`, so no leave fires.
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert_eq!(owned.interface.last_event(), None);
}

#[test]
fn leave_far_away_seldom_no_op_with_a_real_master() {
    // A bot serving a real player never abandons that player's group, however far it has strayed:
    // `leave_far_away_useful` returns false on `HasRealPlayerMaster` (the seam here) before any
    // grouper/progress branch. This is the reachable no-op for the Seldom leaf now that bots never
    // self-group — a master-less bot in a group is always a Solo grouper and leaves.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.level = 30;
    let mut iface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: false,
        leader_level: 30,
        leader_guild_id: 0,
    });
    iface.with_state(|s| s.has_real_player_master = true);
    owned.interface = iface;

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwaySeldom.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn leave_far_away_seldom_leaves_a_masterless_bot_from_a_safe_group() {
    // With bots no longer self-grouping (`grouper_type` returns `Solo` for any master-less bot), a
    // master-less bot that finds itself in a group with all members safe was pulled in by a human
    // who then left — the solo-grouper branch of `leave_far_away_useful` fires and it leaves
    // immediately, so it goes back to autonomous roaming instead of freezing on a bot-leader's
    // FollowLeader. (The old death-count / 15-minute-staleness branches are now unreachable: the
    // Solo branch returns `true` first for every master-less bot.)
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.level = 30;
    let iface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: false,
        leader_level: 30,
        leader_guild_id: 0,
    });
    // master-less (mock default) → grouper_type is Solo → isUseful is true.
    owned.interface = iface;

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwaySeldom.tick(&mut owned.ctx()),
        BtResult::Success
    );
    assert_eq!(owned.interface.last_event(), Some(MockEvent::LeaveGroup));
}

#[test]
fn leave_far_away_never_fires_for_a_human_grouped_bot_even_without_a_present_master() {
    // The bug: a human-grouped bot whose master is momentarily UNRESOLVABLE (tabbed out / brief
    // disconnect / stale cross-map mirror) reads `has_real_player_master == false`, so the Solo
    // branch used to fire and the bot LEFT the human's party for good. The fix gates on group data:
    // `factory_group_has_real_player` stays true through the blip (a real player is still a member),
    // so `leave_far_away_useful` bails first and the bot stays put. This is the exact same
    // otherwise-leave-worthy state as the masterless test above — only the group gate differs.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.level = 30;
    let mut iface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: true,
        leader_is_afk: false,
        leader_level: 30,
        leader_guild_id: 0,
    });
    // Master not resolvable this instant (the blip), but the party still holds a real player.
    iface.with_state(|s| {
        s.has_real_player_master = false;
        s.group_has_real_player = true;
    });
    owned.interface = iface;

    // Act / Assert: no leave, no event.
    assert_eq!(
        Bt::LeaveFarAwaySeldom.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn leave_far_away_skips_when_a_member_is_unsafe() {
    // Arrange: a member is off-map / mid-teleport (unsafe) — isUseful bails before the death gate,
    // even with a high death count.
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new().with_leave_far_away_facts(BotLeaveFarAwayFacts {
        all_members_safe: false,
        leader_is_afk: true,
        leader_level: 30,
        leader_guild_id: 0,
    });
    owned.blackboard.set(BbKey::DeathCount, BbValue::U32(10));

    // Act / Assert
    assert_eq!(
        Bt::LeaveFarAwaySeldom.tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert_eq!(
        Bt::LeaveFarAwayAfk.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn register_go_hazards_fails_without_a_hazard() {
    // No hazard GO in reach → nothing cached, transparent; MoveAwayFromHazard then no-ops too.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::RegisterGoHazards(177_704, 5.0, 60_000).tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert_eq!(
        Bt::MoveAwayFromHazard.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn distant_hazard_is_remembered_but_not_fled() {
    // Hazard 20y away, radius 5 → cached (within sight) but the bot is clear, so no flee.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 20.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    owned.interface = MockWorld::new()
        .with_nearby_gameobject(177_704, 0xB0_0B)
        .with_gameobject_position(0xB0_0B, 0.0, 0.0, 0.0);
    // It's still registered (cached for later), but the trigger doesn't fire and the flee no-ops.
    assert_eq!(
        Bt::RegisterGoHazards(177_704, 5.0, 60_000).tick(&mut owned.ctx()),
        BtResult::Failure
    );
    assert_eq!(
        Bt::MoveAwayFromHazard.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn move_away_from_a_remembered_hazard_when_standing_in_it() {
    // Standing 2y from a hazard of radius 5 (inside it), no target → register it, then step
    // straight out to 1.5×radius = 7.5y along the bot→hazard axis (angle 0 → +x).
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 2.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    owned.interface = MockWorld::new()
        .with_nearby_gameobject(177_704, 0xB0_0B)
        .with_gameobject_position(0xB0_0B, 0.0, 0.0, 0.0);

    assert_eq!(
        Bt::RegisterGoHazards(177_704, 5.0, 60_000).tick(&mut owned.ctx()),
        BtResult::Success
    );
    let result = Bt::MoveAwayFromHazard.tick(&mut owned.ctx());

    assert_eq!(result, BtResult::Running);
    let moved = owned.interface.events().into_iter().rev().find_map(|e| {
        if let MockEvent::MoveTo { x, y, .. } = e {
            Some((x, y))
        } else {
            None
        }
    });
    let (mx, my) = moved.expect("the bot steps out of the hazard");
    let dist_from_hazard = mx.hypot(my);
    assert!(
        (dist_from_hazard - 7.5).abs() < 0.1,
        "moves to 1.5x radius from the hazard centre, got {dist_from_hazard:.2}y"
    );
}

#[test]
fn a_hazard_is_remembered_after_it_disappears() {
    // Register a hazard, then on a later tick the GO is gone — the bot still flees it until the
    // memory expires. upstream: the stored-hazard duration outliving the source.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 2.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    owned.interface = MockWorld::new()
        .with_nearby_gameobject(177_704, 0xB0_0B)
        .with_gameobject_position(0xB0_0B, 0.0, 0.0, 0.0);
    // Tick 1: register while the GO is visible.
    assert_eq!(
        Bt::RegisterGoHazards(177_704, 5.0, 60_000).tick(&mut owned.ctx()),
        BtResult::Success
    );
    // The GO vanishes, but the memory persists → the bot still flees it.
    owned.interface = MockWorld::new();
    assert_eq!(
        Bt::MoveAwayFromHazard.tick(&mut owned.ctx()),
        BtResult::Running
    );
    // After the duration the memory expires → no more flee.
    owned.time_ms = 80_000;
    assert_eq!(
        Bt::MoveAwayFromHazard.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn move_away_steps_clear_of_every_hazard() {
    // Standing in hazard A at (0,0); a second hazard B at (10,0). Both radius 5. The escape must
    // clear BOTH — the straight-out angle (+x, 7.5y) lands inside B, so the search rotates to a
    // direction that's clear of A and B.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 0,
    };
    owned.interface =
        MockWorld::new().with_gameobject_hazards(177_704, &[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0)]);

    assert_eq!(
        Bt::RegisterGoHazards(177_704, 5.0, 60_000).tick(&mut owned.ctx()),
        BtResult::Success
    );
    let result = Bt::MoveAwayFromHazard.tick(&mut owned.ctx());

    assert_eq!(result, BtResult::Running);
    let (mx, my) = owned
        .interface
        .events()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            MockEvent::MoveTo { x, y, .. } => Some((x, y)),
            _ => None,
        })
        .expect("the bot steps out of the hazards");
    assert!(
        mx.hypot(my) >= 5.0,
        "clear of hazard A, got {:.2}y",
        mx.hypot(my)
    );
    assert!(
        (mx - 10.0).hypot(my) >= 5.0,
        "clear of hazard B, got {:.2}y",
        (mx - 10.0).hypot(my)
    );
}

#[test]
fn carry_flag_to_base_fails_when_not_carrying() {
    // Not a flag carrier → transparent, the rest of the BG tree runs.
    let mut owned = TestCtxOwned::new();
    assert_eq!(
        Bt::CarryFlagToBase.tick(&mut owned.ctx()),
        BtResult::Failure
    );
}

#[test]
fn carry_flag_to_base_runs_the_carrier_home() {
    // Carrier 50y from its base stand → run toward it.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
        map_id: 489,
    };
    owned.interface = MockWorld::new().with_wsg_carry_home(40.0, 30.0, 0.0);

    let result = Bt::CarryFlagToBase.tick(&mut owned.ctx());

    assert_eq!(result, BtResult::Running);
    assert!(
        owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { x, y, .. }
                if (*x - 40.0).abs() < 0.1 && (*y - 30.0).abs() < 0.1)),
        "carrier moves toward its base flag stand"
    );
}

#[test]
fn carry_flag_to_base_holds_at_the_stand() {
    // Carrier already on its base stand → hold (the ActivateAreaTrigger upkeep scores it).
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.pos = playerbot_world::BotPosition {
        x: 40.0,
        y: 30.0,
        z: 0.0,
        o: 0.0,
        map_id: 489,
    };
    owned.interface = MockWorld::new().with_wsg_carry_home(40.0, 30.0, 0.0);

    let result = Bt::CarryFlagToBase.tick(&mut owned.ctx());

    assert_eq!(result, BtResult::Success);
    assert!(
        !owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { .. })),
        "an arrived carrier holds, it does not re-issue a move"
    );
}

#[test]
fn social_actions_fail_when_interface_refuses() {
    let mut mock = BtTestWorld::new(); // all results default to false
    let mut owned = TestCtxOwned::new();
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);

    assert_eq!(Bt::LeaveGroup.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AcceptReadyCheck.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AcceptTradeRequest.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AcceptDuelRequest.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::DeclineDuelRequest.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::AcceptSummon.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::UseMeetingStone.tick(&mut ctx), BtResult::Failure);
}

// ── Trainer / talents ─────────────────────────────────────────────

#[test]
fn purpose_is_town_reads_the_blackboard_discriminant() {
    use crate::engine::blackboard::{Key, Value};
    let mut owned = TestCtxOwned::new();
    let mut ctx = owned.ctx();
    // Unset → defaults to Quest → not Town.
    assert_eq!(Bt::PurposeIsTown.tick(&mut ctx), BtResult::Failure);
    // Gather → not Town.
    ctx.blackboard.set(
        Key::BotPurpose,
        Value::U32(crate::bot::purpose::Purpose::Gather.as_u32()),
    );
    assert_eq!(Bt::PurposeIsTown.tick(&mut ctx), BtResult::Failure);
    // Town → Success.
    ctx.blackboard.set(
        Key::BotPurpose,
        Value::U32(crate::bot::purpose::Purpose::Town.as_u32()),
    );
    assert_eq!(Bt::PurposeIsTown.tick(&mut ctx), BtResult::Success);
}

// ── cross-class reactive combat ──────────────────────────

/// Raid target icons are 1..=8 everywhere (`parse_rti` stores them, `rti_icon_name` prints
/// them, `get_unit_with_raid_icon` takes them). This arm used to treat the setting as 0-based
/// and add one, so `rti moon` (5) hunted the SQUARE (6) and `rti skull` (8) was dropped
/// entirely by a `< 8` guard — the two most-used marks silently misbehaving.
#[test]
fn preferred_rti_icon_is_taken_literally_not_shifted() {
    let mut mock = BtTestWorld::new();
    // Only the skull (8) is painted; nothing wears cross (7) or the square (6).
    mock.raid_icon_units.insert(8, 4242);
    let mut owned = TestCtxOwned::new();
    owned.settings.preferred_rti_icon = Some(crate::bot::settings::RTI_SKULL);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    assert_eq!(
        Bt::AttackRtiPriority.tick(&mut ctx),
        BtResult::Success,
        "a bot preferring skull must engage the skull-marked mob, not be dropped by a bounds check"
    );
    assert_eq!(
        ctx.pending_target.get(),
        Some(4242),
        "it must attack the mob wearing icon 8, taken literally"
    );
}

#[test]
fn wait_for_attack_fails_without_target() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::WaitForAttack.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn preheal_and_heal_interrupt_are_stubs() {
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::PreHeal.tick(&mut owned.ctx()), BtResult::Failure);
    assert_eq!(Bt::HealInterrupt.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn rpg_heal_skips_non_healers() {
    // Arrange: a DPS bot (default role) standing next to a hurt friendly NPC.
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::new().with_injured_friendly_npc();

    // Act
    let result = Bt::RpgHeal.tick(&mut owned.ctx());

    // Assert: the IsHeal gate rejects it before any cast.
    assert_eq!(result, BtResult::Failure);
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn rpg_heal_requires_a_hurt_friendly_npc_nearby() {
    // Arrange: a healer with a hurt party (self at half health) but NO hurt
    // friendly NPC nearby — the RpgHealTrigger gate is closed.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.health = 50;
    owned.snap.self_.max_health = 100;
    owned.snap.self_.is_alive = true;

    let mut ctx = owned.ctx();
    ctx.role = BotRole::HEAL;
    ctx.class = crate::bot::state::PlayerClass::Priest;
    let result = Bt::RpgHeal.tick(&mut ctx);

    // Assert: no candidate NPC → Failure, nothing cast.
    assert_eq!(result, BtResult::Failure);
    assert!(owned.interface.last_event().is_none());
}

#[test]
fn rpg_heal_casts_the_class_heal_when_gate_open_and_party_hurt() {
    // Arrange: a priest healer at half health, with a hurt friendly NPC
    // wandering nearby (the trigger). upstream casts "lesser heal on party";
    // PartyMemberToHeal resolves to self here (no group), so it heals itself.
    let mut owned = TestCtxOwned::new();
    owned.snap.self_.health = 50;
    owned.snap.self_.max_health = 100;
    owned.snap.self_.is_alive = true;
    owned.interface = MockWorld::new().with_injured_friendly_npc();

    let mut ctx = owned.ctx();
    ctx.role = BotRole::HEAL;
    ctx.class = crate::bot::state::PlayerClass::Priest;
    let bot_handle = ctx.bot_handle;
    let result = Bt::RpgHeal.tick(&mut ctx);

    // Assert: the efficient class heal (Lesser Heal) was cast on self.
    assert_eq!(result, BtResult::Success);
    assert_eq!(
        owned.interface.last_event(),
        Some(MockEvent::CastSpell {
            spell: crate::data::spells::vanilla::priest::LESSER_HEAL,
            target: bot_handle,
        })
    );
}

// ── threat strategy (HighThreatTrigger / ThreatMultiplier) ─────────

#[test]
fn relative_threat_is_zero_without_a_group_tank() {
    // upstream: maxThreat < 0 (no tank found) → 0.
    assert!(relative_threat_pct(500.0, -1.0, true, false).abs() < f32::EPSILON);
}

#[test]
fn relative_threat_is_max_when_tank_has_no_aggro() {
    // upstream: target in combat, tank threat 0, not fleeing → 100.
    assert!((relative_threat_pct(10.0, 0.0, true, false) - 100.0).abs() < f32::EPSILON);
}

#[test]
fn relative_threat_is_zero_against_a_fleeing_mob() {
    // upstream: maxThreat > 0 && fleeing → 0 (don't throttle on a runner).
    assert!(relative_threat_pct(90.0, 100.0, true, true).abs() < f32::EPSILON);
}

#[test]
fn relative_threat_is_the_ratio_of_tank_threat() {
    assert!((relative_threat_pct(80.0, 100.0, true, false) - 80.0).abs() < f32::EPSILON);
    assert!((relative_threat_pct(50.0, 100.0, true, false) - 50.0).abs() < f32::EPSILON);
}

#[test]
fn high_threat_does_not_hold_below_the_band() {
    assert!(!high_threat_holds(79.0, None, 100.0));
}

#[test]
fn high_threat_holds_in_the_band_without_a_projection() {
    // No rising-threat projection (just-sampled or threat flat/falling) → hold.
    assert!(high_threat_holds(85.0, None, 100.0));
}

#[test]
fn high_threat_yields_when_projection_stays_below_the_tank() {
    // Rising, but projected to remain under the tank in 5s → keep DPSing.
    assert!(!high_threat_holds(85.0, Some(90.0), 100.0));
}

#[test]
fn high_threat_holds_when_projection_overtakes_the_tank() {
    // Rising and projected to pass the tank → hold the rotation.
    assert!(high_threat_holds(85.0, Some(120.0), 100.0));
}

#[test]
fn high_threat_leaf_fails_without_a_group() {
    // upstream ThreatMultiplier: ungrouped → multiplier 1.0 (no throttle).
    // `owned.ctx()` carries no group_state, so the leaf bails immediately.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::HighThreat.tick(&mut owned.ctx()), BtResult::Failure);
}

#[test]
fn aoe_threat_is_zero_without_a_group() {
    // upstream `ThreatValue::Calculate`: no group → 0 (the multiplier never suppresses solo).
    let mut mock = BtTestWorld::new();
    let attacker: UnitHandle = 0x500;
    mock.unit_threats.insert((attacker, 0), 90.0);

    let mut owned = TestCtxOwned::new();
    owned.attackers.push(attacker);
    let ctx = ctx_with_iface(&mut owned, &mut mock);

    assert!(aoe_threat_pct(&ctx).abs() < f32::EPSILON);
}

#[test]
fn aoe_cast_not_suppressed_without_the_threat_strategy() {
    // upstream: the `threat` multiplier is only installed by the opt-in `threat` strategy, so a
    // default random bot (`-threat`) never suppresses AoE, however high its aoe threat.
    use crate::engine::group_state::GroupState;

    let mut mock = BtTestWorld::new();
    let attacker: UnitHandle = 0x500;
    let tank: UnitHandle = 0x600;
    mock.group_snapshots.insert(
        attacker,
        MockUnit {
            is_alive: true,
            in_combat: true,
            ..Default::default()
        },
    );
    mock.group_snapshots.insert(
        tank,
        MockUnit {
            is_alive: true,
            ..Default::default()
        },
    );
    mock.unit_threats.insert((attacker, 0), 90.0);
    mock.unit_threats.insert((attacker, tank), 100.0);

    let mut gs = GroupState::default();
    gs.coordination.set_main_tank(tank);

    let mut owned = TestCtxOwned::new();
    owned.attackers.push(attacker);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.group_state = Some(&gs);
    // No `threat` strategy is set → the multiplier is inert.

    assert!(!aoe_threat_suppressed(&ctx));
}

#[test]
fn aoe_cast_suppressed_at_high_aoe_threat_in_a_group() {
    // upstream `ThreatMultiplier`: grouped + `threat` strategy + aoe threat ≥ 50% → AoE actions
    // are zeroed (the Sel falls through to single-target).
    use crate::engine::group_state::GroupState;

    let mut mock = BtTestWorld::new();
    let attacker: UnitHandle = 0x500;
    let tank: UnitHandle = 0x600;
    mock.group_snapshots.insert(
        attacker,
        MockUnit {
            is_alive: true,
            in_combat: true,
            ..Default::default()
        },
    );
    mock.group_snapshots.insert(
        tank,
        MockUnit {
            is_alive: true,
            ..Default::default()
        },
    );
    // Bot holds 60% of the tank's threat on the attacker → over the 50% band.
    mock.unit_threats.insert((attacker, 0), 60.0);
    mock.unit_threats.insert((attacker, tank), 100.0);

    let mut gs = GroupState::default();
    gs.coordination.set_main_tank(tank);

    let mut owned = TestCtxOwned::new();
    owned.attackers.push(attacker);
    // The `threat` multiplier is opt-in via the `threat` strategy; any slot satisfies the
    // cross-state `has_any` gate.
    owned.settings.strategies.set(
        crate::bot::settings::BotStateKind::Combat,
        StrategyFlags::THREAT,
    );
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.group_state = Some(&gs);

    assert!((aoe_threat_pct(&ctx) - 60.0).abs() < f32::EPSILON);
    assert!(aoe_threat_suppressed(&ctx));
}

#[test]
fn class_snare_dispatches_per_class() {
    // upstream's `SnareTargetTrigger`s (Concussive Shot, Entangling Roots, Hammer of Justice, Frost
    // Shock), Curse of Exhaustion, and design §16 D40's for the classes upstream leaves out: every
    // 1.12 class stops a fleeing mob its own way, with its highest rank.
    let snare = |class| class_snare(class).map(|(s, _)| s.raw());
    assert_eq!(snare(PlayerClass::Hunter), Some(5116));
    assert_eq!(snare(PlayerClass::Druid), Some(9853));
    assert_eq!(snare(PlayerClass::Paladin), Some(10308));
    assert_eq!(snare(PlayerClass::Warlock), Some(18223));
    assert_eq!(snare(PlayerClass::Shaman), Some(10473));
    assert_eq!(snare(PlayerClass::Warrior), Some(7373));
    assert_eq!(snare(PlayerClass::Mage), Some(25304));
    assert_eq!(snare(PlayerClass::Rogue), Some(11286));
    assert_eq!(snare(PlayerClass::Priest), Some(18807));
    assert_eq!(snare(PlayerClass::DeathKnight), None);
}

#[test]
fn snare_fleeing_target_catches_a_chasing_attacker() {
    // Arrange: a hunter with a moving attacker that is chasing someone (and not yet snared).
    let mut mock = BtTestWorld::new();
    let runner: UnitHandle = 0x700;
    mock.group_snapshots.insert(
        runner,
        MockUnit {
            is_alive: true,
            is_moving: true,
            in_combat: true,
            current_target: 0x999,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    // It is chasing a group member, so it is fighting the party.
    owned.snap.group_members[0] = 0x999;
    owned.snap.group_size = 1;
    owned.attackers.push(runner);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Hunter;

    // Act / Assert: the snare fires.
    assert_eq!(Bt::SnareFleeingTarget.tick(&mut ctx), BtResult::Success);
}

#[test]
fn snare_fleeing_target_leaves_a_mob_fighting_a_stranger_alone() {
    // Arrange: a druid near a mob that is chasing someone outside the party (S, 2026-12-06: a
    // druid in S's party rooted mobs that were never going to aggro on them).
    let mut mock = BtTestWorld::new();
    let runner: UnitHandle = 0x700;
    mock.group_snapshots.insert(
        runner,
        MockUnit {
            is_alive: true,
            is_moving: true,
            in_combat: true,
            current_target: 0x888,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.snap.group_members[0] = 0x999;
    owned.snap.group_size = 1;
    owned.attackers.push(runner);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Druid;

    // Act / Assert: no root.
    assert_eq!(Bt::SnareFleeingTarget.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn snare_fleeing_target_ignores_a_standing_attacker() {
    // Arrange: a hunter with an attacker that is neither fleeing nor chasing (idle).
    let mut mock = BtTestWorld::new();
    let stander: UnitHandle = 0x700;
    mock.group_snapshots.insert(
        stander,
        MockUnit {
            is_alive: true,
            is_moving: false,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    owned.attackers.push(stander);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Hunter;

    // Act / Assert: nothing to snare.
    assert_eq!(Bt::SnareFleeingTarget.tick(&mut ctx), BtResult::Failure);
}

#[test]
fn snare_fleeing_target_has_a_warrior_hamstring_a_runner() {
    // Arrange: a warrior (design §16 D40: Hamstring) with a chasing attacker.
    let mut mock = BtTestWorld::new();
    let runner: UnitHandle = 0x700;
    mock.group_snapshots.insert(
        runner,
        MockUnit {
            is_alive: true,
            is_moving: true,
            in_combat: true,
            current_target: 0x999,
            ..Default::default()
        },
    );

    let mut owned = TestCtxOwned::new();
    // It is chasing a group member, so it is fighting the party.
    owned.snap.group_members[0] = 0x999;
    owned.snap.group_size = 1;
    owned.attackers.push(runner);
    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.class = PlayerClass::Warrior;

    // Act / Assert: it snares the runner.
    assert_eq!(Bt::SnareFleeingTarget.tick(&mut ctx), BtResult::Success);
}

#[test]
fn attack_rti_priority_uses_assigned_icons_in_kill_order() {
    // Bot is assigned star (1) and skull (8). Both are painted on
    // separate mobs. The bot should engage skull first because the
    // canonical kill order puts it at the top, regardless of the
    // order the assignments were made.
    use crate::engine::group_state::GroupState;

    let mut mock = BtTestWorld::new();
    let mob_star: UnitHandle = 0xA000;
    let mob_skull: UnitHandle = 0xB000;
    mock.raid_icon_units.insert(1, mob_star);
    mock.raid_icon_units.insert(8, mob_skull);

    let mut owned = TestCtxOwned::new();
    let bot_handle: UnitHandle = 0x1234;

    let mut gs = GroupState::default();
    gs.coordination.assign_tank_target(bot_handle, 1); // star first
    gs.coordination.assign_tank_target(bot_handle, 8); // then skull

    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = bot_handle;
    ctx.group_state = Some(&gs);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(
        ctx.pending_target.get(),
        Some(mob_skull),
        "assigned icons must walk canonical kill order (skull before star)"
    );
}

#[test]
fn attack_rti_priority_ignores_unassigned_painted_icons() {
    // Bot is assigned only square (6), but skull (8) is also
    // painted. The leaf must engage the assigned square, not
    // skull — the preferred/canonical-kill-order phases only
    // run as a fallback when the assigned set yields nothing.
    use crate::engine::group_state::GroupState;

    let mut mock = BtTestWorld::new();
    let mob_square: UnitHandle = 0xC000;
    let mob_skull: UnitHandle = 0xD000;
    mock.raid_icon_units.insert(6, mob_square);
    mock.raid_icon_units.insert(8, mob_skull);

    let mut owned = TestCtxOwned::new();
    let bot_handle: UnitHandle = 0x2345;

    let mut gs = GroupState::default();
    gs.coordination.assign_tank_target(bot_handle, 6);

    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = bot_handle;
    ctx.group_state = Some(&gs);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.pending_target.get(), Some(mob_square));
}

#[test]
fn attack_rti_priority_falls_back_when_assigned_icon_not_painted() {
    // Bot is assigned skull (8), but nothing is painted with
    // skull. A cross (7) is painted though — the canonical
    // kill-order fallback should pick it up.
    use crate::engine::group_state::GroupState;

    let mut mock = BtTestWorld::new();
    let mob_cross: UnitHandle = 0xE000;
    mock.raid_icon_units.insert(7, mob_cross);

    let mut owned = TestCtxOwned::new();
    let bot_handle: UnitHandle = 0x3456;

    let mut gs = GroupState::default();
    gs.coordination.assign_tank_target(bot_handle, 8);

    let mut ctx = ctx_with_iface(&mut owned, &mut mock);
    ctx.bot_handle = bot_handle;
    ctx.group_state = Some(&gs);
    assert_eq!(Bt::AttackRtiPriority.tick(&mut ctx), BtResult::Success);
    assert_eq!(ctx.pending_target.get(), Some(mob_cross));
}

#[test]
fn throttle_enforces_cooldown_after_success() {
    // A child that always returns Success must still be throttled once
    // the cooldown has been armed.
    let tree = Bt::throttle(10_000, Bt::HoldPosition); // HoldPosition returns Success.
    let mut owned = TestCtxOwned::new();

    owned.time_ms = 10_000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);

    // Within the cooldown window — throttle must inhibit.
    owned.time_ms = 15_000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Failure);

    // After cooldown — child fires again.
    owned.time_ms = 21_000;
    assert_eq!(tree.tick(&mut owned.ctx()), BtResult::Success);
}

/// Live 1.12 `spell_template` masks for the three abilities the form gate exists for:
/// Maul r1 `stances = 144` (bear 5 | dire bear 8), Overpower r1 `stances = 0x1_0000` (battle
/// stance 17), Ambush r1 `stances = 0x2000_0000` (the stealth form 30, which `Stealth` (1784)
/// enters — it is a `SPELL_AURA_MOD_SHAPESHIFT` with misc value 30).
fn form_ability(id: u32, stances: u32) -> playerbot_world::BotSpellInfo {
    playerbot_world::BotSpellInfo {
        id,
        is_valid: true,
        stances,
        ..playerbot_world::BotSpellInfo::default()
    }
}

/// Since the server enforces `GetErrorAtShapeshiftedCast`, a rotation that lists a form
/// ability unconditionally would re-attempt a refused cast every tick for the whole fight.
/// `cast` drops it instead, so the priority `Sel` falls through to the next ability.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
#[test]
fn a_form_ability_is_not_attempted_out_of_its_form() {
    const MAUL: u32 = 6807;
    const OVERPOWER: u32 = 7384;
    const AMBUSH: u32 = 8676;
    const FORM_CAT: u8 = 1;
    const FORM_BEAR: u8 = 5;
    const FORM_BATTLESTANCE: u8 = 17;
    const FORM_DEFENSIVESTANCE: u8 = 18;
    const FORM_STEALTH: u8 = 30;

    // Whether the bot actually sent the cast, with its form set to `form`.
    let attempted = |form: u8, spell: u32| -> bool {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.shapeshift_form = form;
        owned.interface.with_state(|state| {
            for (id, stances) in [
                (MAUL, 144u32),
                (OVERPOWER, 0x0001_0000),
                (AMBUSH, 0x2000_0000),
            ] {
                state.spell_info.insert(id, form_ability(id, stances));
            }
        });
        let target = owned.interface.bot_self();
        let _ = cast(&mut owned.ctx(), SpellId(spell), target);
        owned
            .interface
            .events()
            .iter()
            .any(|event| matches!(event, MockEvent::CastSpell { spell: cast_id, .. } if cast_id.raw() == spell))
    };

    // A feral druid's Maul: bear and dire bear only.
    for form in [0, FORM_CAT, FORM_BATTLESTANCE] {
        assert!(
            !attempted(form, MAUL),
            "Maul must not be attempted in form {form}"
        );
    }
    assert!(attempted(FORM_BEAR, MAUL), "Maul is cast in bear form");

    // A warrior's Overpower: battle stance only.
    for form in [0, FORM_DEFENSIVESTANCE] {
        assert!(
            !attempted(form, OVERPOWER),
            "Overpower must not be attempted in form {form}"
        );
    }
    assert!(
        attempted(FORM_BATTLESTANCE, OVERPOWER),
        "Overpower is cast in battle stance"
    );

    // A rogue's Ambush: the stealth form only.
    assert!(
        !attempted(0, AMBUSH),
        "Ambush must not be attempted out of stealth"
    );
    assert!(
        attempted(FORM_STEALTH, AMBUSH),
        "Ambush is cast from the stealth form"
    );
}

/// The filter is a conservative under-approximation of the server's rule: it must never
/// suppress a cast the server would have taken. 244 live rows name a form in `Stances` **and**
/// carry `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` — Renew, Thorns, Power Word: Fortitude,
/// Dispel Magic, every priest and druid buff a caster may still use out of form. Reading
/// `stances` without that bit would silently disarm most of the priest and druid kit.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:425-430)
#[test]
fn a_spell_allowed_while_not_shapeshifted_is_still_attempted_out_of_form() {
    /// Renew rank 1 — `stances = 0x8000_0000`, `attributesex2 & 0x8_0000` set. Live values.
    const RENEW: u32 = 139;

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.shapeshift_form = 0;
    owned.interface.with_state(|state| {
        state.spell_info.insert(
            RENEW,
            playerbot_world::BotSpellInfo {
                id: RENEW,
                is_valid: true,
                stances: 0x8000_0000,
                attributes_ex2: 0x0008_0000,
                ..playerbot_world::BotSpellInfo::default()
            },
        );
    });
    let target = owned.interface.bot_self();

    let _ = cast(&mut owned.ctx(), SpellId(RENEW), target);

    assert!(
        owned.interface.events().iter().any(
            |event| matches!(event, MockEvent::CastSpell { spell, .. } if spell.raw() == RENEW)
        ),
        "Renew names a form but is castable out of one — the filter must not suppress it"
    );
}

/// A spell with no form requirement at all — the overwhelming majority — is never touched by
/// the gate, and the gate never even reads the bot's form for one.
#[test]
fn a_spell_with_no_form_masks_is_unaffected() {
    /// Sinister Strike rank 1 — `stances = 0`, `stancesnot = 0`.
    const SINISTER_STRIKE: u32 = 1752;

    let mut owned = TestCtxOwned::new();
    owned.snap.self_.shapeshift_form = 30;
    owned.interface.with_state(|state| {
        state
            .spell_info
            .insert(SINISTER_STRIKE, form_ability(SINISTER_STRIKE, 0));
    });
    let target = owned.interface.bot_self();

    let _ = cast(&mut owned.ctx(), SpellId(SINISTER_STRIKE), target);

    assert!(
        owned.interface.events().iter().any(
            |event| matches!(event, MockEvent::CastSpell { spell, .. } if spell.raw() == SINISTER_STRIKE)
        ),
        "a spell with no Stances/StancesNot is cast in any form"
    );
}

/// A cast the map says is not ready must never be issued, even with an EMPTY local ledger.
///
/// The bot's `BotTimers` cache could not be the gate: bot decision runs against a read-only
/// snapshot of the map where `cast_spell` merely records an intent for the apply phase and
/// answers `true` unconditionally, so the `spell_cooldown_ms` read that used to arm the cache
/// straight afterwards always saw the map as it was *before* the cast — 0 — and `set_cooldown`
/// discarded it. Nothing ever armed the cache, so a five-minute ability was re-picked every
/// tick, and since `boost()` is the first child of every class combat `Sel!` that Success
/// starved the whole rotation below it.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady`
#[test]
fn a_cast_is_refused_while_the_map_still_holds_the_cooldown() {
    const RAPID_FIRE: SpellId = SpellId(3045);
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .spell_cooldown(RAPID_FIRE.0, 240_000)
        .build();
    assert!(
        !owned.timers.spell_on_cooldown(RAPID_FIRE, owned.time_ms),
        "the local ledger starts empty — this is the state the decide phase leaves it in"
    );
    {
        let mut ctx = owned.ctx();
        let me = ctx.bot_handle;
        assert_eq!(cast(&mut ctx, RAPID_FIRE, me), BtResult::Failure);
    }
    assert!(
        !owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::CastSpell { .. })),
        "no cast may be issued for a spell the map reports on cooldown"
    );
    assert!(
        owned.timers.spell_on_cooldown(RAPID_FIRE, owned.time_ms),
        "the refusal must seed the local cache so later ticks short-circuit cheaply"
    );
}

/// The same spell, ready on the map, still casts — the gate must not be a blanket refusal.
#[test]
fn a_ready_cast_is_still_issued() {
    const RAPID_FIRE: SpellId = SpellId(3045);
    let mut owned = TestCtxOwned::new();
    {
        let mut ctx = owned.ctx();
        let me = ctx.bot_handle;
        assert_eq!(cast(&mut ctx, RAPID_FIRE, me), BtResult::Success);
    }
    assert!(
        owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, playerbot_world::MockEvent::CastSpell { .. })),
        "a ready spell must still be cast"
    );
}

/// A ground-targeted area spell at a point beyond its range, or out of sight, is not attempted: the map's
/// `CheckRange` refuses it, and the leaf would otherwise be re-picked every tick without the bot ever
/// closing in. In range and in sight it is cast at the target's position.
#[test]
fn a_ground_aoe_is_cast_only_at_a_point_in_range_and_in_sight() {
    const BLIZZARD: SpellId = SpellId(10);
    let tick = |dist: f32, los: bool| {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.current_target = 100;
        owned.interface = MockWorld::default().with_unit_dist(dist);
        owned.interface.with_state(|s| {
            s.spell_max_range.insert(BLIZZARD.0, 30.0);
            s.has_los_default = los;
        });
        let result = Bt::CastAoEOnTarget(BLIZZARD).tick(&mut owned.ctx());
        let cast = owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::CastSpellPos { spell, .. } if *spell == BLIZZARD));
        (result, cast)
    };
    assert_eq!(
        tick(20.0, true),
        (BtResult::Success, true),
        "in range and in sight"
    );
    assert_eq!(tick(40.0, true), (BtResult::Failure, false), "beyond range");
    assert_eq!(
        tick(20.0, false),
        (BtResult::Failure, false),
        "out of sight"
    );
}

/// A travel destination on another map is the boat leg's: its coordinates mean nothing on this
/// continent, so the walk leg never heads "toward" them — live, a bot whose boat leg could not
/// board walked a straight line from Elwynn into Burning Steppes toward Mulgore's (-2812, -687).
/// The dest is dropped so the chooser picks again.
#[test]
fn the_walk_leg_never_walks_toward_another_maps_coordinates() {
    use crate::engine::blackboard::{Key, Value};
    let mut owned = TestCtxOwned::new();
    set_taxi_dest(&mut owned, -2_812.0, -687.0);
    owned.blackboard.set(Key::TravelDestMap, Value::U32(1));
    let result = Bt::TravelToBlackboard.tick(&mut owned.ctx());
    assert_eq!(result, BtResult::Failure);
    assert!(
        !owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { .. })),
        "no step toward another continent's coordinates"
    );
    assert_eq!(owned.blackboard.get_vec3(Key::TravelDest), None);
}

/// The tank 60 yards off at 30% health — it chased a caster down the tunnel: the healer walks into
/// heal range before it casts (upstream's "reach party member to heal"), and once it is in range it
/// heals. Live (R10 dl3) the priest stood still out of range, fighting on its own, until the tank died.
#[test]
fn a_healer_walks_into_heal_range_of_a_far_wounded_tank_then_heals() {
    use playerbot_world::BotPosition;
    const TANK: UnitHandle = 0x10;
    let tank = MockUnit {
        is_alive: true,
        health: 30,
        max_health: 100,
        pos: BotPosition {
            x: 60.0,
            ..BotPosition::default()
        },
        ..MockUnit::default()
    };
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .unit(TANK, tank)
        .unit_distance(TANK, 60.0)
        .build();
    // Lesser Heal reaches 40 yards.
    owned
        .interface
        .with_state(|s| s.spell_max_range.insert(2050, 40.0));
    owned.snap.group_members[0] = TANK;
    owned.snap.group_size = 1;
    owned.snap.self_.health = 100;
    owned.snap.self_.max_health = 100;
    let heal = Bt::HealLowest(SpellId(2050), 0.5);

    assert_eq!(heal.tick(&mut owned.ctx()), BtResult::Running);
    let events = owned.interface.events();
    assert!(
        events.iter().any(|e| match e {
            MockEvent::Follow { target, .. } | MockEvent::Chase(target) => *target == TANK,
            // The chase into range plans a point 39.5 yards short of the tank.
            MockEvent::MoveTo { x, .. } => (*x - 20.5).abs() < 1.0,
            _ => false,
        }),
        "closes on the tank: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, MockEvent::CastSpell { .. })),
        "no cast out of range: {events:?}"
    );

    owned
        .interface
        .with_state(|s| s.unit_distance.insert(TANK, 20.0));
    assert_eq!(
        heal.tick(&mut owned.ctx()),
        BtResult::Success,
        "in range: heals"
    );
}

/// Run `tick_follow` once for a bot of a bot-led run (D27) whose leader is `leader`, with the core
/// group master a human (`0xDEAD_BEEF`), returning the result.
fn follow_in_a_led_run(iface: &mut playerbot_world::MockWorld, leader: u64) -> BtResult {
    let mut owned = TestCtxOwned::new();
    let mut settings = crate::bot::settings::BotSettings::default();
    settings.coordinator.follow_leader = Some(leader);
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.settings = &settings;
    ctx.master_guid = Some(0xDEAD_BEEF);
    ctx.bot_handle = 0x1234_5678;
    tick_follow(&mut ctx)
}

/// The follow targets `iface` recorded.
fn followed(iface: &playerbot_world::MockWorld) -> Vec<u64> {
    iface
        .events()
        .iter()
        .filter_map(|e| match e {
            MockEvent::Follow { target, .. } => Some(*target),
            _ => None,
        })
        .collect()
}

/// D27 (R13, prod): while a bot leads the run its followers follow the leader, never the human
/// master the core group names — the human is not their movement master then.
#[test]
fn in_a_bot_led_run_a_follower_follows_the_leader_not_the_human() {
    const LEADER: u64 = 0x77;
    let mut iface = MockWorld::builder()
        .unit(
            LEADER,
            MockUnit {
                is_alive: true,
                ..MockUnit::default()
            },
        )
        .unit_distance(LEADER, 20.0)
        .unit_distance(0xDEAD_BEEF, 20.0)
        .build();
    assert_eq!(follow_in_a_led_run(&mut iface, LEADER), BtResult::Success);
    let targets = followed(&iface);
    assert!(
        !targets.contains(&0xDEAD_BEEF),
        "followed the human: {targets:?}"
    );
    assert!(
        targets.contains(&LEADER)
            || iface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { .. })),
        "moved toward the leader: {:?}",
        iface.events()
    );
}

/// D27: a dead (or out-of-instance) leader is waited for where the follower stands — not swapped
/// for the human, not travelled after out of the dungeon.
#[test]
fn a_follower_waits_for_a_dead_leader_instead_of_following_the_human() {
    const LEADER: u64 = 0x77;
    let mut iface = MockWorld::builder()
        .unit(
            LEADER,
            MockUnit {
                is_alive: false,
                ..MockUnit::default()
            },
        )
        .unit_distance(LEADER, 20.0)
        .unit_distance(0xDEAD_BEEF, 20.0)
        .build();
    assert_eq!(follow_in_a_led_run(&mut iface, LEADER), BtResult::Success);
    assert!(followed(&iface).is_empty(), "{:?}", iface.events());
    assert!(travel_targets(&iface).is_empty());
    assert!(iface.events().contains(&MockEvent::StopMoving));
}

/// D27: the leader itself follows nobody while it leads (between its orders it stays put).
#[test]
fn the_leader_of_a_bot_led_run_follows_nobody() {
    let mut iface = MockWorld::builder()
        .unit_distance(0xDEAD_BEEF, 20.0)
        .build();
    assert_eq!(
        follow_in_a_led_run(&mut iface, 0x1234_5678),
        BtResult::Success
    );
    assert!(followed(&iface).is_empty(), "{:?}", iface.events());
}

/// Tick `Bt::FaceTarget` for a bot at the origin facing `facing` (radians) whose target stands at
/// `(10, 0)`, returning the facings it asked for.
fn face_target_turns(facing: f32) -> Vec<f32> {
    use playerbot_world::BotPosition;
    const ME: u64 = 0x1234_5678;
    const MOB: u64 = 0x99;
    let at = |x: f32, o: f32| MockUnit {
        is_alive: true,
        pos: BotPosition {
            x,
            y: 0.0,
            z: 0.0,
            o,
            map_id: 0,
        },
        ..MockUnit::default()
    };
    let mut iface = MockWorld::builder()
        .unit(ME, at(0.0, facing))
        .unit(MOB, at(10.0, 0.0))
        .build();
    let mut owned = TestCtxOwned::new();
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.bot_handle = ME;
    ctx.pending_target.set(Some(MOB));
    assert_eq!(Bt::FaceTarget.tick(&mut ctx), BtResult::Success);
    iface
        .events()
        .iter()
        .filter_map(|e| match e {
            MockEvent::SetFacing(o) => Some(*o),
            _ => None,
        })
        .collect()
}

/// A bot with its back to its target turns to face it; one already facing it (inside upstream's
/// `CAST_ANGLE_IN_FRONT` arc) does not re-send a turn every tick.
#[test]
fn a_bot_turns_to_face_its_target_only_when_not_facing_it() {
    let turned = face_target_turns(std::f32::consts::PI);
    assert_eq!(turned.len(), 1, "its back was turned: {turned:?}");
    assert!(turned.first().is_some_and(|o| o.abs() < 1e-3), "{turned:?}");
    assert!(face_target_turns(0.3).is_empty(), "already facing it");
}

/// Tick `Bt::CloseToTarget(30)` for a caster at the origin whose target (in the fight) stands 40
/// yards east, with a pack nobody pulled beside the first yards of the way; `leader` names a bot-led run's
/// leader. Returns the result and whether it chased.
fn step_in_past_a_pack(leader: Option<u64>) -> (BtResult, bool) {
    use playerbot_world::BotPosition;
    const ME: u64 = 0x1234_5678;
    const MOB: u64 = 0x99;
    const NEXT_PACK: u64 = 0x9A;
    let at = |x: f32, y: f32, in_combat: bool| MockUnit {
        is_alive: true,
        in_combat,
        pos: BotPosition {
            x,
            y,
            z: 0.0,
            o: 0.0,
            map_id: 0,
        },
        ..MockUnit::default()
    };
    let mut iface = MockWorld::builder()
        .unit(ME, at(0.0, 0.0, true))
        .unit(MOB, at(40.0, 0.0, true))
        .unit(NEXT_PACK, at(4.0, 4.0, false))
        .unit_distance(MOB, 40.0)
        .aggro_reach(NEXT_PACK, 5.0)
        .build();
    let mut owned = TestCtxOwned::new();
    let mut settings = crate::bot::settings::BotSettings::default();
    settings.coordinator.follow_leader = leader;
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.settings = &settings;
    ctx.bot_handle = ME;
    ctx.pending_target.set(Some(MOB));
    let result = Bt::CloseToTarget(30.0).tick(&mut ctx);
    let chased = iface.events().iter().any(|e| {
        matches!(
            e,
            MockEvent::Chase(_) | MockEvent::Follow { .. } | MockEvent::MoveTo { .. }
        )
    });
    (result, chased)
}

/// R13 (the user watching): in a bot-led run a caster never steps in for range past a pack
/// nobody pulled — the step would drag that pack into the fight (a ninja pull). Outside a led run
/// the approach is the bot's own, as before.
#[test]
fn a_follower_never_steps_into_an_unpulled_pack_to_reach_its_target() {
    let (result, chased) = step_in_past_a_pack(Some(0x77));
    assert_eq!(result, BtResult::Failure);
    assert!(!chased, "walked into the next pack");
    let (result, chased) = step_in_past_a_pack(None);
    assert_eq!(result, BtResult::Running);
    assert!(chased, "the approach outside a led run");
}

/// R13: in a bot-led run a follower loots around the leader, and the leader around itself — never
/// within a few yards of the human, who trails the group (nobody looted a corpse of the run).
#[test]
fn in_a_bot_led_run_the_loot_range_is_the_leaders() {
    const LEADER: u64 = 0x77;
    let cfg = crate::config::get();
    let mut iface = MockWorld::builder().build();
    let mut owned = TestCtxOwned::new();
    let mut settings = crate::bot::settings::BotSettings::default();
    settings.coordinator.follow_leader = Some(LEADER);
    let mut ctx = make_test_ctx_with(
        &owned.nearby,
        &owned.attackers,
        &mut iface,
        &mut owned.blackboard,
        &mut owned.timers,
        &mut owned.throttles,
        &mut owned.threat_log,
        &mut owned.hazards,
    );
    ctx.settings = &settings;
    ctx.master_guid = Some(0xDEAD_BEEF);
    ctx.bot_handle = 0x1234_5678;
    assert_eq!(
        crate::engine::bt::loot::loot_range(&ctx),
        (LEADER, cfg.group_member_loot_distance)
    );
    ctx.bot_handle = LEADER;
    assert_eq!(
        crate::engine::bt::loot::loot_range(&ctx),
        (LEADER, cfg.loot_distance)
    );
}

#[test]
fn a_character_on_auto_is_not_commanded_by_another_master() {
    // No master, or the bot as its own master (a player's character on Auto): no other master,
    // so the in-passing gathering gate stays open.
    let mut owned = TestCtxOwned::new();
    assert_eq!(Bt::HasOtherMaster.tick(&mut owned.ctx()), BtResult::Failure);
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(ctx.bot_handle);
    assert_eq!(Bt::HasOtherMaster.tick(&mut ctx), BtResult::Failure);
    assert_eq!(Bt::HasMaster.tick(&mut ctx), BtResult::Success);
    // A player commanding the bot is another master.
    ctx.master_guid = Some(0xBEEF);
    assert_eq!(Bt::HasOtherMaster.tick(&mut ctx), BtResult::Success);
}
