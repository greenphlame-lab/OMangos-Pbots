//! "Cast spell X on creature/object Y" quest credit: who a cast's landing rewards, which struck
//! targets count, and when a channel credits — `Player::RewardPlayerAndGroupAtCast` as reached
//! from `Spell::DoAllEffectOnTarget` (unit and gameobject arms) and from `Spell::update`'s
//! channel-completion walk.

use shared::ObjectGuid;
use tokio::time::Instant;

use super::cast_state;
use super::harness::TestMap;
use crate::entities::{self, Entity};
use crate::spells;

/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `TARGET_GAMEOBJECT`.
const TARGET_GAMEOBJECT: u32 = 23;
/// `TARGET_UNIT` — any unit.
const TARGET_UNIT: u32 = 25;
/// The spell the objective asks for.
const QUEST_SPELL: u32 = 90_001;
/// The objective's quest.
const QUEST: u32 = 9_001;
/// The creature the objective names.
const MARK_ENTRY: u32 = 4_242;
/// The object the objective names.
const OBJECT_ENTRY: u32 = 175_200;
/// A 10-second `SpellDuration.dbc` row.
const DURATION_10S: u32 = 1;

/// A zeroed dummy spell aimed at `target`.
fn dummy_at(target: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = QUEST_SPELL;
    spell.effect = [EFFECT_DUMMY, 0, 0];
    spell.implicit_target_a = [target, 0, 0];
    spell
}

/// A map carrying `spell`, a 10 s duration row, and a quest asking for `count` casts of
/// [`QUEST_SPELL`] on `credited` (a creature entry, or a negated object entry).
fn fixture_with(spell: spells::SpellTemplate, credited: i32, count: u32) -> TestMap {
    let mut fixture = TestMap::new().with_spells([spell]).with_dbc(|dbc| {
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(DURATION_10S),
                duration: 10_000,
                duration_per_level: 0,
                max_duration: 10_000,
            });
    });
    let mut quest = crate::quests::QuestTemplate {
        entry: QUEST,
        max_level: 255,
        ..Default::default()
    };
    quest.req_creature_or_go[0] = credited;
    quest.req_creature_count[0] = count;
    quest.req_spell[0] = QUEST_SPELL;
    fixture.map().sim.quest_store =
        std::sync::Arc::new(crate::quests::QuestStore::from_templates([quest]));
    fixture
}

/// A level-60 player with [`QUEST`] in progress.
fn questing_player(fixture: &mut TestMap) -> ObjectGuid {
    let player = fixture.spawn_player(|player| player.level = 60);
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
        p.quest_log.push(entities::QuestSlot {
            quest: QUEST,
            status: crate::quests::status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        });
    }
    player
}

/// A creature of the objective's entry.
fn mark(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.entry = MARK_ENTRY;
        creature.level = 60;
    })
}

/// The objective's count on `player`.
fn credit(fixture: &mut TestMap, player: ObjectGuid) -> u8 {
    match fixture.map().sim.map.get(player) {
        Some(Entity::Player(p)) => p.quest_log.first().map_or(0, |slot| slot.counts[0]),
        _ => 0,
    }
}

fn cast(fixture: &mut TestMap, caster: ObjectGuid, target: ObjectGuid) {
    cast_state::execute_cast(
        fixture.map(),
        caster,
        QUEST_SPELL,
        target,
        0,
        None,
        None,
        true,
    );
}

fn creature_entry(credited: u32) -> i32 {
    i32::try_from(credited).expect("entry fits i32")
}

/// A pet's cast on a quest creature credits the pet's player: the reward goes to the caster's
/// `GetBeneficiaryPlayer()`, not only to a caster that is itself a player.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1336-1341,
/// `affectiveCaster->GetBeneficiaryPlayer()`), classic/src/game/Entities/Unit.cpp
/// `Unit::GetBeneficiaryPlayer` (:6488)
#[tokio::test]
async fn a_pets_cast_on_a_quest_creature_credits_its_player() {
    let mut fixture = fixture_with(dummy_at(TARGET_UNIT), creature_entry(MARK_ENTRY), 2);
    let hunter = questing_player(&mut fixture);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);
    super::lifecycle_tests::tame(&mut fixture, hunter, pet, 60);
    let target = mark(&mut fixture);

    cast(&mut fixture, pet, target);

    assert_eq!(
        credit(&mut fixture, hunter),
        1,
        "the pet's player is the beneficiary of its cast"
    );
}

/// A pet is no "cast on creature" target, whatever its entry: `!IsPet()` gates the reward.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1339,
/// `!static_cast<Creature*>(unit)->IsPet()`)
#[tokio::test]
async fn a_cast_on_a_pet_of_the_quest_entry_credits_nothing() {
    let mut fixture = fixture_with(dummy_at(TARGET_UNIT), creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let owner = fixture.spawn_player(|player| player.level = 60);
    let pet = mark(&mut fixture);
    super::lifecycle_tests::tame(&mut fixture, owner, pet, 60);

    cast(&mut fixture, player, pet);

    assert_eq!(credit(&mut fixture, player), 0, "a pet is never credited");
}

/// An auto-repeat or next-swing spell credits nothing on landing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1339,
/// `!IsAutoRepeat() && !IsNextMeleeSwingSpell(m_spellInfo)`)
#[tokio::test]
async fn an_auto_repeat_or_next_swing_landing_credits_nothing() {
    let mut auto_repeat = dummy_at(TARGET_UNIT);
    auto_repeat.attributes_ex2 |= spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    let mut fixture = fixture_with(auto_repeat, creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let target = mark(&mut fixture);
    cast(&mut fixture, player, target);
    assert_eq!(
        credit(&mut fixture, player),
        0,
        "an auto-repeat credits nothing"
    );

    let mut next_swing = dummy_at(TARGET_UNIT);
    // `SPELL_ATTR_ON_NEXT_SWING`.
    next_swing.attributes |= 0x0000_0400;
    let mut fixture = fixture_with(next_swing, creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let target = mark(&mut fixture);
    cast(&mut fixture, player, target);
    assert_eq!(
        credit(&mut fixture, player),
        0,
        "a next-swing spell credits nothing"
    );
}

/// A creature the cast missed still counts: the reward follows every processed creature entry,
/// whatever its hit result.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1336-1341, after
/// both the `SPELL_MISS_NONE` and the miss arms)
#[tokio::test]
async fn a_creature_the_cast_missed_is_still_credited() {
    let mut fixture = fixture_with(dummy_at(TARGET_UNIT), creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let target = mark(&mut fixture);
    fixture.map().sim.school_immunities =
        std::sync::Arc::new(std::collections::HashMap::from([(MARK_ENTRY, 1_u32)]));

    cast(&mut fixture, player, target);

    assert_eq!(
        credit(&mut fixture, player),
        1,
        "the immune creature still counts"
    );
}

/// A channel credits its creature targets once, when it runs its course — not on landing (its
/// channel is already active then), and not when it is cancelled.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1339,
/// `!IsChannelActive()`), `Spell::_handle_immediate_phase` (:3489-3493, the channel opens before
/// `handle_immediate` lands the targets), `Spell::update` (:3674-3694, the `m_timer == 0` walk)
#[tokio::test]
async fn a_channel_credits_its_creature_when_it_completes() {
    let mut channel = dummy_at(TARGET_UNIT);
    channel.attributes_ex |= 0x0000_0040;
    channel.duration_index = DURATION_10S;
    let mut fixture = fixture_with(channel, creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let target = mark(&mut fixture);

    cast(&mut fixture, player, target);
    assert_eq!(
        credit(&mut fixture, player),
        0,
        "no credit while the channel runs"
    );

    fixture.map().cancel_spell_channel(player);
    assert_eq!(
        credit(&mut fixture, player),
        0,
        "a cancelled channel credits nothing"
    );

    cast(&mut fixture, player, target);
    fixture
        .map()
        .tick_spell_channels(Instant::now() + std::time::Duration::from_secs(11));
    assert_eq!(
        credit(&mut fixture, player),
        1,
        "the channel that ran its course credits its target"
    );
}

/// A channel whose pushback eats the last of its time has run its course: `DelayedChannel` drives
/// `m_timer` to 0 and the next `Spell::update` takes the `m_timer == 0` arm, which credits the
/// channel's targets before `finish()`, exactly as a channel that ran out on its own.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DelayedChannel` (:6856-6860),
/// `Spell::update` (:3674-3694, the `m_timer == 0` walk)
#[tokio::test]
async fn a_channel_pushed_back_to_its_end_credits_its_creature() {
    /// `AURA_INTERRUPT_FLAG_DAMAGE_CHANNEL_DURATION`.
    const DAMAGE_CHANNEL_DURATION: u32 = 0x4000;
    let mut channel = dummy_at(TARGET_UNIT);
    channel.attributes_ex |= 0x0000_0040;
    channel.duration_index = DURATION_10S;
    channel.channel_interrupt_flags = DAMAGE_CHANNEL_DURATION;
    let mut fixture = fixture_with(channel, creature_entry(MARK_ENTRY), 2);
    let player = questing_player(&mut fixture);
    let target = mark(&mut fixture);
    let foe = fixture.spawn_creature(|creature| creature.level = 60);

    cast(&mut fixture, player, target);
    let now = Instant::now();
    if let Some(open) = fixture.map().sim.cast.channels.get_mut(&player) {
        open.ends_at = now + std::time::Duration::from_millis(100);
    }
    fixture
        .map()
        .spell_pushback(player, foe, super::DamageKind::Direct, now);

    assert!(
        !fixture.map().sim.cast.channels.contains_key(&player),
        "the pushback ends the channel"
    );
    assert_eq!(
        credit(&mut fixture, player),
        1,
        "and the channel that reached its end credits its target"
    );
}

/// A cast on a quest object credits it once, to the beneficiary player — not once from the effect
/// pass and again from the target's landing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget(GOTargetInfo*)`
/// (:1576-1582)
#[tokio::test]
async fn a_cast_on_a_quest_object_credits_it_once() {
    let mut fixture = fixture_with(
        dummy_at(TARGET_GAMEOBJECT),
        -creature_entry(OBJECT_ENTRY),
        2,
    );
    let player = questing_player(&mut fixture);
    let object = fixture.spawn_gameobject(|object| {
        object.entry = OBJECT_ENTRY;
        object.go_type = entities::go_type::GOOBER;
    });

    cast(&mut fixture, player, object);

    assert_eq!(credit(&mut fixture, player), 1, "one cast, one credit");
}

/// A pet's cast on a quest object credits its player, and a channel on one credits it at
/// completion.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget(GOTargetInfo*)`
/// (:1578-1581, `m_caster->GetBeneficiaryPlayer()`), `Spell::update` (:3696-3704)
#[tokio::test]
async fn object_credit_follows_the_beneficiary_and_the_channel() {
    let mut fixture = fixture_with(
        dummy_at(TARGET_GAMEOBJECT),
        -creature_entry(OBJECT_ENTRY),
        3,
    );
    let hunter = questing_player(&mut fixture);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);
    super::lifecycle_tests::tame(&mut fixture, hunter, pet, 60);
    let object = fixture.spawn_gameobject(|object| {
        object.entry = OBJECT_ENTRY;
        object.go_type = entities::go_type::GOOBER;
    });
    cast(&mut fixture, pet, object);
    assert_eq!(
        credit(&mut fixture, hunter),
        1,
        "the pet's player is credited"
    );

    let mut channel = dummy_at(TARGET_GAMEOBJECT);
    channel.attributes_ex |= 0x0000_0040;
    channel.duration_index = DURATION_10S;
    let mut fixture = fixture_with(channel, -creature_entry(OBJECT_ENTRY), 3);
    let player = questing_player(&mut fixture);
    let object = fixture.spawn_gameobject(|object| {
        object.entry = OBJECT_ENTRY;
        object.go_type = entities::go_type::GOOBER;
    });
    cast(&mut fixture, player, object);
    assert_eq!(
        credit(&mut fixture, player),
        0,
        "no credit while the channel runs"
    );
    fixture
        .map()
        .tick_spell_channels(Instant::now() + std::time::Duration::from_secs(11));
    assert_eq!(
        credit(&mut fixture, player),
        1,
        "the completed channel credits it"
    );
}
