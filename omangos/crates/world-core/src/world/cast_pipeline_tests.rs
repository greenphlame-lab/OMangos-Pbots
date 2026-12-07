//! The cast pipeline's `Spell::CheckCast` / `Spell::Prepare` / `Spell::cast` parity: the gates a
//! player's cast is held to when it starts AND again when its bar runs out, what a cast strips off
//! its caster, what it costs, and how long it takes.

use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::cast_state::{self, ItemCast, begin_cast};
use super::harness::TestMap;
use super::{Outgoing, aura_state};
use crate::auras;
use crate::entities::{Entity, OwnedItem};
use crate::spells::{self, CastFailure as Reason, SpellTemplate};

/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `TARGET_UNIT_ENEMY`.
const TARGET_UNIT_ENEMY: u32 = 6;
/// `TARGET_UNIT_FRIEND`.
const TARGET_UNIT_FRIEND: u32 = 21;
/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_CREATE_ITEM`.
const EFFECT_CREATE_ITEM: i32 = 24;
/// `SPELL_EFFECT_WEAPON_DAMAGE`.
const EFFECT_WEAPON_DAMAGE: i32 = 58;
/// `SPELL_EFFECT_CHARGE`.
const EFFECT_CHARGE: i32 = 96;
/// `SPELL_AURA_DUMMY` — an inert aura carrier.
const AURA_DUMMY: u32 = 4;
/// `SPELL_DAMAGE_CLASS_RANGED`.
const DAMAGE_CLASS_RANGED: u8 = 3;
/// `CLASS_MAGE`.
const CLASS_MAGE: u8 = 8;
/// The instant (0 ms) `SpellCastTimes.dbc` row.
const CAST_INSTANT: u32 = 1;
/// A 3-second `SpellCastTimes.dbc` row.
const CAST_3S: u32 = 16;
/// A 30-yard `SpellRange.dbc` row.
const RANGE_30: u32 = 4;
/// The reason byte's offset in a failed `SMSG_CAST_RESULT`.
const REASON_OFFSET: usize = 5;

/// A zeroed spell with `id`.
fn spell(id: u32) -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = id;
    spell
}

/// A 30-yard, 3-second, 100-mana Frostbolt-shaped nuke.
fn nuke(id: u32) -> SpellTemplate {
    let mut nuke = spell(id);
    nuke.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    nuke.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    nuke.base_points = [99, 0, 0];
    nuke.base_dice = [1, 0, 0];
    nuke.die_sides = [1, 0, 0];
    nuke.casting_time_index = CAST_3S;
    nuke.range_index = RANGE_30;
    nuke.mana_cost = 100;
    nuke
}

/// A self-applied inert aura whose `AuraInterruptFlags` are `flags`.
fn self_aura(id: u32, flags: u32) -> SpellTemplate {
    let mut aura = spell(id);
    aura.effect = [EFFECT_APPLY_AURA, 0, 0];
    aura.apply_aura = [AURA_DUMMY, 0, 0];
    aura.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    aura.aura_interrupt_flags = flags;
    aura
}

/// The common DBC rows: the 3-second cast and the 30-yard range.
fn dbc_rows(fixture: TestMap) -> TestMap {
    fixture.with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
    })
}

/// [`dbc_rows`] plus the instant cast time and the players' shared faction: race 1 maps to a
/// template friendly to itself, so two race-1 players may assist each other (`CanAssistSpell`,
/// which a `TARGET_UNIT_FRIEND` slot's fill asks before listing its unit). [`FOE_TEMPLATE`] is a
/// creature faction hostile to them.
fn friendly_players(fixture: TestMap) -> TestMap {
    /// The players' shared faction template.
    const PLAYER_TEMPLATE: u32 = 1;
    fixture.with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_spell_cast_time(CAST_INSTANT, 0);
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(FOE_TEMPLATE, 20, 0b10, 0b10, 0b01);
    })
}

/// A creature faction template hostile to [`friendly_players`]' race-1 players.
const FOE_TEMPLATE: u32 = 2;

/// A level-60 mage with 1000 of 1000 mana who knows `known`.
fn mage(fixture: &mut TestMap, known: &[u32]) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.class = CLASS_MAGE;
        player.level = 60;
        player.power = 1000;
        player.max_power = 1000;
        player.spells.extend_from_slice(known);
    })
}

/// The reason byte of the last failed `SMSG_CAST_RESULT` `player` was sent.
fn last_failure(fixture: &mut TestMap, player: ObjectGuid) -> Option<u8> {
    fixture
        .drain_packets(player)
        .iter()
        .rev()
        .find_map(|packet| match packet {
            Outgoing::Packet { opcode, body }
                if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
            {
                body.get(REASON_OFFSET).copied()
            }
            _ => None,
        })
}

/// The whole body of the last failed `SMSG_CAST_RESULT` `player` was sent.
fn last_failure_body(fixture: &mut TestMap, player: ObjectGuid) -> Option<Vec<u8>> {
    fixture
        .drain_packets(player)
        .iter()
        .rev()
        .find_map(|packet| match packet {
            Outgoing::Packet { opcode, body }
                if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
            {
                Some(body.clone())
            }
            _ => None,
        })
}

/// `who`'s current mana (the player's primary pool).
fn mana(fixture: &mut TestMap, who: ObjectGuid) -> u32 {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(player)) => player.power,
        _ => 0,
    }
}

/// How many of `entry` `who` holds anywhere, and how many of those sit in the bank.
fn held(fixture: &mut TestMap, who: ObjectGuid, entry: u32) -> (u32, u32) {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(player)) => player
            .items
            .iter()
            .filter(|item| item.entry == entry)
            .fold((0, 0), |(all, bank), item| {
                let banked = super::is_bank_slot(item.bag, item.slot);
                (all + item.count, bank + if banked { item.count } else { 0 })
            }),
        _ => (0, 0),
    }
}

/// An item stack at `(bag 255, slot)`.
fn stack(guid_counter: u32, entry: u32, slot: u8, count: u32) -> OwnedItem {
    let mut item = OwnedItem::test_dummy(guid_counter);
    item.entry = entry;
    item.slot = slot;
    item.count = count;
    item
}

/// Whether `who` holds an aura of `spell`.
fn has_aura(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// Refills `who`'s mana to 1000 of 1000. Adding an aura re-derives a fixture player's stats, and
/// with no class-level rows in the fixture that empties the pool.
fn refill(fixture: &mut TestMap, who: ObjectGuid) {
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(who) {
        player.max_power = 1000;
        player.power = 1000;
    }
}

/// A plain client cast: no item, no trade slot, no ground destination.
fn cast(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: Option<ObjectGuid>) -> bool {
    begin_cast(fixture.map(), caster, spell, target, None, None, None)
}

/// Runs the cast-completion tick at `at`.
fn complete(fixture: &mut TestMap, at: Instant) {
    cast_state::finish_casts(fixture.map(), at);
}

/// An item cast costs no power: a warrior (no mana at all) uses an item whose spell lists a 90-mana
/// cost and is not refused `NO_POWER`, and a mage using a 195-mana item spell keeps every point.
///
/// Live: Magic Dust (item 2091) casts Sleep 1090 at `manacost 90`, `powertype 0`; Blazing Emblem
/// casts 13744 at `manacost 195`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CalculatePowerCost` (:6313-6315),
/// `Spell::CheckPower` (:6375-6377), `Spell::TakePower` (:4381-4382)
#[tokio::test]
async fn an_item_cast_costs_no_power() {
    const ITEM_SPELL: u32 = 13_744;
    // A dummy effect, not an aura: an aura landing re-derives the player's stats, which would move
    // the mana pool for reasons unrelated to the cost.
    let mut item_spell = spell(ITEM_SPELL);
    item_spell.effect = [EFFECT_DUMMY, 0, 0];
    item_spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    item_spell.mana_cost = 195;
    let mut fixture = TestMap::new().with_spells([item_spell]);
    let item = |counter| {
        Some(ItemCast {
            item: ObjectGuid::from_high_counter(shared::HighGuid::Item, counter),
            base_charges: 0,
        })
    };

    // A warrior has no mana to pay with.
    let warrior = fixture.spawn_player(|player| player.level = 60);
    let _ = fixture.drain_packets(warrior);
    assert!(
        begin_cast(
            fixture.map(),
            warrior,
            ITEM_SPELL,
            None,
            item(900),
            None,
            None
        ),
        "the item's spell is free, so the warrior is not refused"
    );
    assert_eq!(last_failure(&mut fixture, warrior), None, "no NO_POWER");

    // A mage keeps the mana the spell lists.
    let mage = mage(&mut fixture, &[]);
    assert!(begin_cast(
        fixture.map(),
        mage,
        ITEM_SPELL,
        None,
        item(901),
        None,
        None
    ));
    assert_eq!(mana(&mut fixture, mage), 1000, "an item cast takes no mana");
}

/// Reagents are counted and taken outside the bank only. A reagent banked away does not satisfy
/// the cast, and when the bags hold one the bank's stack is left alone.
///
/// Live: Arcane Brilliance (23028) takes one Arcane Powder (17020).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6585-6589,
/// `HasItemCount(itemid, itemcount)`) and `Spell::TakeReagents` (:4483, `DestroyItemCount`),
/// whose `inBankAlso` defaults to `false` (Player.h:1090, :1156)
#[tokio::test]
async fn reagents_in_the_bank_neither_count_nor_leave_it() {
    const BRILLIANCE: u32 = 23_028;
    const ARCANE_POWDER: u32 = 17_020;
    let mut brilliance = self_aura(BRILLIANCE, 0);
    brilliance.reagents[0] = (ARCANE_POWDER, 1);
    let mut fixture = TestMap::new().with_spells([brilliance]);
    let mage = mage(&mut fixture, &[BRILLIANCE]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        // Core bank slot 39.
        player.items.push(stack(
            1,
            ARCANE_POWDER,
            crate::inventory::BANK_ITEM_START,
            20,
        ));
    }
    let _ = fixture.drain_packets(mage);

    assert!(
        !cast(&mut fixture, mage, BRILLIANCE, None),
        "powder in the bank does not count"
    );
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::REAGENTS.get()),
        "SPELL_FAILED_REAGENTS"
    );

    // One powder in the backpack: the cast goes, and the one it takes is that one.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(stack(2, ARCANE_POWDER, 23, 1));
    }
    assert!(cast(&mut fixture, mage, BRILLIANCE, None));
    assert_eq!(
        held(&mut fixture, mage, ARCANE_POWDER),
        (20, 20),
        "the backpack powder was spent and the bank's twenty are untouched"
    );
}

/// A cast pays its power before its reagents leave the bags: `Spell::cast` runs `TakePower()` then
/// `TakeReagents()`, so the caster's client hears its mana drop before the reagent stack shrinks.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` — `TakePower(); TakeReagents();
/// TakeAmmo();` (:3276-3278)
#[tokio::test]
async fn a_cast_takes_its_power_before_its_reagents() {
    const BRILLIANCE: u32 = 23_028;
    const ARCANE_POWDER: u32 = 17_020;
    const COST: u32 = 100;
    let mut brilliance = spell(BRILLIANCE);
    // A dummy effect, not an aura: an aura landing re-derives the player's stats and moves the pool.
    brilliance.effect = [EFFECT_DUMMY, 0, 0];
    brilliance.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    brilliance.mana_cost = COST;
    brilliance.reagents[0] = (ARCANE_POWDER, 1);
    let mut fixture = TestMap::new().with_spells([brilliance]);
    let mage = mage(&mut fixture, &[BRILLIANCE]);
    let powder = stack(1, ARCANE_POWDER, 23, 5);
    let powder_guid = powder.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(powder);
    }
    let _ = fixture.drain_packets(mage);

    assert!(cast(&mut fixture, mage, BRILLIANCE, None), "the cast goes");

    let packets = fixture.drain_packets(mage);
    let position = |(want_opcode, want_body): (wire::ServerOpcode, Vec<u8>)| {
        packets.iter().position(|packet| {
            matches!(packet, Outgoing::Packet { opcode, body }
                if *opcode == want_opcode && *body == want_body)
        })
    };
    let mana_drop = position(crate::update::power_update_of(mage, 0, 1000 - COST))
        .expect("the caster hears its mana drop");
    let reagent = position(crate::update::stack_count_update(powder_guid, 4))
        .expect("the caster hears its reagent stack shrink");
    assert!(
        mana_drop < reagent,
        "TakePower runs before TakeReagents (power at {mana_drop}, reagent at {reagent})"
    );
}

/// A reagent-listing spell, a self-cast dummy: Arcane Brilliance's shape with one Arcane Powder.
fn reagent_spell(id: u32, reagent: u32) -> SpellTemplate {
    let mut reagent_spell = spell(id);
    // A dummy effect, not an aura: an aura landing re-derives the player's stats and moves the pool.
    reagent_spell.effect = [EFFECT_DUMMY, 0, 0];
    reagent_spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    reagent_spell.reagents[0] = (reagent, 1);
    reagent_spell
}

/// A triggered cast leaves its reagents in the bags and its power in the pool: a proc's or a
/// script's triggered spell whose template lists a reagent and a mana cost takes neither, whatever
/// cost its caller priced it at. `m_ignoreCosts` is set for every triggered spell cast without
/// `TRIGGERED_FORCE_COSTS`, `TakeReagents` returns on it ("reagents used in triggered spell removed
/// by original spell or don't must be removed"), and `m_powerCost` is never computed for a
/// triggered spell.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:448, :467), `Spell::CheckCast`
/// (:5151-5153), `Spell::TakeReagents` (:4442-4443), `Spell::IgnoreItemRequirements` (:6406-6407)
#[tokio::test]
async fn a_triggered_cast_takes_neither_its_reagents_nor_its_power() {
    const BRILLIANCE: u32 = 23_028;
    const ARCANE_POWDER: u32 = 17_020;
    let mut brilliance = reagent_spell(BRILLIANCE, ARCANE_POWDER);
    brilliance.mana_cost = 100;
    let mut fixture = TestMap::new().with_spells([brilliance]);
    let mage = mage(&mut fixture, &[BRILLIANCE]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(stack(1, ARCANE_POWDER, 23, 5));
    }

    cast_state::execute_cast(fixture.map(), mage, BRILLIANCE, mage, 100, None, None, true);

    assert_eq!(
        held(&mut fixture, mage, ARCANE_POWDER),
        (5, 0),
        "a triggered cast takes no reagent"
    );
    assert_eq!(
        mana(&mut fixture, mage),
        1000,
        "a triggered cast takes no mana"
    );
}

/// A cast item that is itself the spell's reagent, on its last expendable charge, counts as one
/// more of that reagent: the cast destroys the reagent count PLUS the item, taken together by
/// `DestroyItemCount` in bag order, and `TakeCastItem` then has nothing left to do.
///
/// The port took the reagent count (which, in bag order, was the cast item itself) and then
/// found no cast item to consume, so the second stack kept one it should have lost.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::TakeReagents` (:4458-4470, `++itemcount`,
/// `m_CastItem = nullptr`)
#[tokio::test]
async fn a_used_up_cast_item_that_is_its_own_reagent_counts_as_one_more() {
    const SPELL: u32 = 20_001;
    const REAGENT: u32 = 20_002;
    let mut fixture = TestMap::new().with_spells([reagent_spell(SPELL, REAGENT)]);
    let mage = mage(&mut fixture, &[]);
    let mut cast_item = stack(1, REAGENT, 23, 1);
    cast_item.spell_charges = -1;
    let cast_guid = cast_item.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(cast_item);
        player.items.push(stack(2, REAGENT, 24, 5));
    }

    assert!(begin_cast(
        fixture.map(),
        mage,
        SPELL,
        None,
        Some(ItemCast {
            item: cast_guid,
            base_charges: -1,
        }),
        None,
        None,
    ));

    assert_eq!(
        held(&mut fixture, mage, REAGENT),
        (4, 0),
        "the reagent and the used-up cast item both leave the bags"
    );
}

/// A cast item that is itself the spell's reagent but is NOT used up by this cast (an expendable
/// with charges to spare) stops being the cast item: only the reagent count is taken, and no charge
/// is spent on it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::TakeReagents` (:4458-4470, `m_CastItem =
/// nullptr` whatever the charges), `Spell::TakeCastItem` (:4316, `if (!m_CastItem) return;`)
#[tokio::test]
async fn a_cast_item_that_is_its_own_reagent_spends_no_charge() {
    const SPELL: u32 = 20_001;
    const REAGENT: u32 = 20_002;
    let mut fixture = TestMap::new().with_spells([reagent_spell(SPELL, REAGENT)]);
    let mage = mage(&mut fixture, &[]);
    let mut cast_item = stack(1, REAGENT, 23, 3);
    cast_item.spell_charges = -3;
    let cast_guid = cast_item.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(cast_item);
    }

    assert!(begin_cast(
        fixture.map(),
        mage,
        SPELL,
        None,
        Some(ItemCast {
            item: cast_guid,
            base_charges: -3,
        }),
        None,
        None,
    ));

    let charges = match fixture.map().sim.map.get(mage) {
        Some(Entity::Player(player)) => player
            .items
            .iter()
            .find(|item| item.guid == cast_guid)
            .map(|item| item.spell_charges),
        _ => None,
    };
    assert_eq!(
        held(&mut fixture, mage, REAGENT),
        (2, 0),
        "one reagent taken"
    );
    assert_eq!(charges, Some(-3), "no charge is spent on the reagent item");
}

/// The check before the cast counts a used-up cast item as one more of its own reagent too: a lone
/// item on its last expendable charge cannot be both the item the spell is used from and the one
/// reagent it consumes, so the cast is refused `SPELL_FAILED_REAGENTS` (naming the reagent) and the
/// item stays in the bags. With a second one carried the same cast goes through.
///
/// The port's check counted the bags alone, admitted the cast, and then `TakeReagents` asked for
/// two and found one.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6571-6593, `if CastItem is
/// also spell reagent` → `++itemcount` → `HasItemCount(itemid, itemcount)`)
#[tokio::test]
async fn a_lone_used_up_cast_item_cannot_also_be_its_own_reagent() {
    const SPELL: u32 = 20_001;
    const REAGENT: u32 = 20_002;
    let mut fixture = TestMap::new().with_spells([reagent_spell(SPELL, REAGENT)]);
    let mage = mage(&mut fixture, &[]);
    let mut cast_item = stack(1, REAGENT, 23, 1);
    cast_item.spell_charges = -1;
    let cast_guid = cast_item.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(cast_item);
    }
    let _ = fixture.drain_packets(mage);
    let item = ItemCast {
        item: cast_guid,
        base_charges: -1,
    };

    assert!(
        !begin_cast(fixture.map(), mage, SPELL, None, Some(item), None, None),
        "the used-up cast item is one more reagent than the bags hold"
    );
    let body = last_failure_body(&mut fixture, mage);
    assert_eq!(
        body.as_ref()
            .and_then(|body| body.get(REASON_OFFSET))
            .copied(),
        Some(Reason::REAGENTS.get()),
        "SPELL_FAILED_REAGENTS"
    );
    assert_eq!(
        body.as_ref()
            .and_then(|body| body.get(REASON_OFFSET + 1..REASON_OFFSET + 5))
            .map(<[u8]>::to_vec),
        Some(REAGENT.to_le_bytes().to_vec()),
        "the refusal names the reagent"
    );
    assert_eq!(
        held(&mut fixture, mage, REAGENT),
        (1, 0),
        "nothing is taken"
    );

    // A second one carried: two are needed and two are there.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(stack(2, REAGENT, 24, 1));
    }
    assert!(begin_cast(
        fixture.map(),
        mage,
        SPELL,
        None,
        Some(item),
        None,
        None
    ));
    assert_eq!(
        held(&mut fixture, mage, REAGENT),
        (0, 0),
        "the reagent and the used-up cast item both leave the bags"
    );
}

/// A spell naming a tool item (`Spell.Totem1/2`) needs it carried: no Earth Totem, no Strength of
/// Earth Totem. The refusal names the tool, and a cast that goes through does not consume it.
///
/// Live: Strength of Earth Totem 8075 is `totem1 = 5175` (Earth Totem), `totem2 = 0`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6596-6614) and
/// `Spell::SendCastResult`'s `SPELL_FAILED_TOTEMS` arm (:3869-3873)
#[tokio::test]
async fn a_tool_spell_is_refused_without_the_tool_and_keeps_it_with() {
    const STRENGTH_OF_EARTH: u32 = 8075;
    const EARTH_TOTEM: u32 = 5175;
    let mut totem = self_aura(STRENGTH_OF_EARTH, 0);
    totem.totems = [EARTH_TOTEM, 0];
    let mut fixture = TestMap::new().with_spells([totem]);
    let shaman = fixture.spawn_player(|player| {
        player.class = 7;
        player.spells.push(STRENGTH_OF_EARTH);
    });
    let _ = fixture.drain_packets(shaman);

    assert!(!cast(&mut fixture, shaman, STRENGTH_OF_EARTH, None));
    let body = last_failure_body(&mut fixture, shaman);
    assert_eq!(
        body.as_ref()
            .and_then(|body| body.get(REASON_OFFSET))
            .copied(),
        Some(Reason::TOTEMS.get()),
        "SPELL_FAILED_TOTEMS"
    );
    assert_eq!(
        body.as_ref()
            .and_then(|body| body.get(REASON_OFFSET + 1..REASON_OFFSET + 5))
            .map(<[u8]>::to_vec),
        Some(EARTH_TOTEM.to_le_bytes().to_vec()),
        "the failure names the missing tool"
    );

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(shaman) {
        player.items.push(stack(1, EARTH_TOTEM, 23, 1));
    }
    assert!(cast(&mut fixture, shaman, STRENGTH_OF_EARTH, None));
    assert_eq!(
        held(&mut fixture, shaman, EARTH_TOTEM),
        (1, 0),
        "a tool is required, never consumed"
    );
}

/// A craft whose product has nowhere to go stops at the end of its bar with the inventory error
/// alone, and keeps its reagents and its mana. The bags are checked for room BEFORE anything is
/// taken, so the reagent's own slot does not count as free.
///
/// Live: Bolt of Runecloth (18401) takes 4 Runecloth (14047) and makes 1 Bolt (14048).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6642-6662), reached from
/// `Spell::cast`'s `CheckCast(false)` (:3197-3206) ahead of `TakePower`/`TakeReagents` (:3277-3279)
#[tokio::test]
async fn a_craft_with_full_bags_keeps_its_reagents_and_mana() {
    const BOLT_RECIPE: u32 = 18_401;
    const RUNECLOTH: u32 = 14_047;
    const BOLT: u32 = 14_048;
    const JUNK: u32 = 2_589;
    let mut recipe = spell(BOLT_RECIPE);
    recipe.effect = [EFFECT_CREATE_ITEM, 0, 0];
    recipe.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    recipe.item_type = [BOLT, 0, 0];
    recipe.reagents[0] = (RUNECLOTH, 4);
    recipe.casting_time_index = CAST_3S;
    recipe.mana_cost = 50;
    let mut fixture = dbc_rows(TestMap::new().with_spells([recipe]).with_stackable_items([
        (RUNECLOTH, 20),
        (BOLT, 10),
        (JUNK, 1),
    ]));
    let tailor = mage(&mut fixture, &[BOLT_RECIPE]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(tailor) {
        // The backpack (slots 23..39): four Runecloth, then fifteen slots of one-off junk.
        player.items.push(stack(1, RUNECLOTH, 23, 4));
        for (counter, slot) in (2..).zip(24..39_u8) {
            player.items.push(stack(counter, JUNK, slot, 1));
        }
    }
    let start = Instant::now();
    assert!(
        cast(&mut fixture, tailor, BOLT_RECIPE, None),
        "the bag check is the cast's END, so the bar starts"
    );
    let _ = fixture.drain_packets(tailor);

    complete(&mut fixture, start + Duration::from_secs(4));

    let sent = fixture.sent_opcodes(tailor);
    assert!(
        sent.contains(&wire::opcodes::SMSG_INVENTORY_CHANGE_FAILURE),
        "the bags-full error is the message"
    );
    assert!(
        !sent.contains(&wire::opcodes::SMSG_SPELL_GO),
        "the craft does not go off"
    );
    assert_eq!(
        held(&mut fixture, tailor, RUNECLOTH),
        (4, 0),
        "reagents kept"
    );
    assert_eq!(held(&mut fixture, tailor, BOLT), (0, 0), "nothing created");
    assert_eq!(mana(&mut fixture, tailor), 1000, "no mana taken");
}

/// A timed cast is re-checked when its bar runs out. A target that died mid-cast cancels the cast
/// on the next update, before anything is spent; one that ran out of range makes the completion
/// fail `OUT_OF_RANGE`. In neither case does the mana go or the spell land.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3555-3561) and `Spell::cast`
/// (:3197-3206 → `CheckRange(false)`, :6216-6249)
#[tokio::test]
async fn a_timed_cast_on_a_dead_or_departed_target_takes_nothing() {
    const FROSTBOLT: u32 = 116;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(FROSTBOLT)]));
    let caster = mage(&mut fixture, &[FROSTBOLT]);
    let start = Instant::now();

    // The target dies two seconds into the bar.
    let doomed = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.health = 1000;
        creature.max_health = 1000;
    });
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(doomed)));
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(doomed) {
        creature.health = 0;
    }
    complete(&mut fixture, start + Duration::from_secs(2));
    assert!(
        !fixture.map().sim.cast.pending.contains_key(&caster),
        "the cast on a dead target is cancelled while the bar is still up"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        !fixture
            .sent_opcodes(caster)
            .contains(&wire::opcodes::SMSG_SPELL_GO),
        "and never goes off"
    );
    assert_eq!(
        mana(&mut fixture, caster),
        1000,
        "no mana spent on a corpse"
    );

    // The target runs to 40 yards — past the 30-yard range and its 3-yard tolerance.
    let runner = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.health = 1000;
        creature.max_health = 1000;
    });
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(runner)));
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(runner) {
        creature.position.x = 40.0;
    }
    let _ = fixture.drain_packets(caster);
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::OUT_OF_RANGE.get()),
        "the completion check refuses a target that left range"
    );
    assert_eq!(mana(&mut fixture, caster), 1000, "and takes no mana");

    // A step past the edge is inside the non-strict tolerance: 31.5 yd on a 30 yd spell lands.
    let edge = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.health = 1000;
        creature.max_health = 1000;
    });
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(edge)));
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(edge) {
        creature.position.x = 31.5;
    }
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        mana(&mut fixture, caster),
        900,
        "the tolerance admits the cast"
    );

    // A creature's bar is re-checked too: the player it aims at runs out of range, and the
    // completion fails instead of landing on them at 40 yards.
    let player = fixture.spawn_player(|player| {
        player.position.x = 10.0;
        player.health = 5000;
        player.max_health = 5000;
    });
    let caster_mob = fixture.spawn_creature(|creature| {
        // A caster mob: its one pool is mana.
        creature.power_type = 0;
        creature.mana = 1000;
        creature.max_mana = 1000;
    });
    let start = Instant::now();
    assert!(
        fixture
            .map()
            .begin_creature_cast(caster_mob, FROSTBOLT, player, start),
        "the creature starts its bar"
    );
    if let Some(Entity::Player(target)) = fixture.map().sim.map.get_mut(player) {
        target.position.x = 40.0;
    }
    complete(&mut fixture, start + Duration::from_secs(4));
    let health = match fixture.map().sim.map.get(player) {
        Some(Entity::Player(target)) => target.health,
        _ => 0,
    };
    assert_eq!(
        health, 5000,
        "the creature's out-of-range Frostbolt never lands"
    );
    let mob_mana = match fixture.map().sim.map.get(caster_mob) {
        Some(Entity::Creature(creature)) => creature.mana,
        _ => 0,
    };
    assert_eq!(mob_mana, 1000, "and costs the creature nothing");
}

/// The completion re-check runs `IsSpellReady` again: a recovery that starts while the bar is up
/// — the spell's own, its category's, or a school lockout — stops the cast `NOT_READY` when the bar
/// runs out, and nothing is spent. A cast carrying `TRIGGERED_IGNORE_COOLDOWNS` skips the re-check
/// as it skipped the first, and a creature's bar is held to it as a player's is.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3197-3206) → `Spell::CheckCast`
/// (:4679-4686, `IsSpellReady` with no `strict` guard)
#[tokio::test]
async fn a_cooldown_started_during_the_bar_stops_the_cast_at_completion() {
    const FROSTBOLT: u32 = 116;
    const FROST_CATEGORY: u32 = 7;
    let mut frostbolt = nuke(FROSTBOLT);
    frostbolt.category = FROST_CATEGORY;
    let mut fixture = dbc_rows(TestMap::new().with_spells([frostbolt]));
    let caster = mage(&mut fixture, &[FROSTBOLT]);
    let target = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.health = 1000;
        creature.max_health = 1000;
    });
    let health = |fixture: &mut TestMap| match fixture.map().sim.map.get(target) {
        Some(Entity::Creature(creature)) => creature.health,
        _ => 0,
    };

    // The category recovery starts two seconds into the bar.
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(target)));
    fixture
        .map()
        .sim
        .cooldown_state
        .category
        .insert((caster, FROST_CATEGORY), start + Duration::from_secs(60));
    let _ = fixture.drain_packets(caster);
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::NOT_READY.get()),
        "the completion re-check refuses a spell whose category is now recovering"
    );
    assert_eq!(mana(&mut fixture, caster), 1000, "and takes no mana");
    assert_eq!(health(&mut fixture), 1000, "and lands nothing");

    // `TRIGGERED_IGNORE_COOLDOWNS` skips it at completion too.
    fixture.map().sim.cooldown_state.category.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    let start = Instant::now();
    fixture.map().sim.cast.next_ignore_cooldowns = true;
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(target)));
    fixture
        .map()
        .sim
        .cooldown_state
        .spell
        .insert((caster, FROSTBOLT), start + Duration::from_secs(60));
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        mana(&mut fixture, caster),
        900,
        "a cast ignoring cooldowns goes off over its own running recovery"
    );

    // A creature's bar: its spell's recovery starts mid-cast.
    let player = fixture.spawn_player(|player| {
        player.position.x = 10.0;
        player.health = 5000;
        player.max_health = 5000;
    });
    let caster_mob = fixture.spawn_creature(|creature| {
        creature.power_type = 0;
        creature.mana = 1000;
        creature.max_mana = 1000;
    });
    let start = Instant::now();
    assert!(
        fixture
            .map()
            .begin_creature_cast(caster_mob, FROSTBOLT, player, start),
        "the creature starts its bar"
    );
    fixture
        .map()
        .sim
        .cooldown_state
        .spell
        .insert((caster_mob, FROSTBOLT), start + Duration::from_secs(60));
    complete(&mut fixture, start + Duration::from_secs(4));
    let player_health = match fixture.map().sim.map.get(player) {
        Some(Entity::Player(target)) => target.health,
        _ => 0,
    };
    assert_eq!(
        player_health, 5000,
        "the creature's recovering Frostbolt never lands"
    );
}

/// A triggered cast keeps its spell's cast time: it holds no cast bar and sends no
/// `SMSG_SPELL_START`, and lands only once that time has run — unless it is
/// `TRIGGERED_INSTANT_CAST`, or its spell costs mana (`IsTriggeredSpellWithRedundantCastTime`: the
/// cast time is only the client's copy of its parent's). A cast whose unit target vanishes before
/// it lands is cancelled; one whose target merely dies is not.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3030-3035, :3088-3097),
/// `Spell::update` (:3531-3535, :3552-3566), `Spell::IsTriggeredSpellWithRedundantCastTime`
/// (:7105-7108); classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:126-127)
#[tokio::test]
async fn a_triggered_cast_with_a_cast_time_lands_once_its_time_has_run() {
    const BOLT: u32 = 70_050;
    const MANA_BOLT: u32 = 70_051;
    let mut bolt = nuke(BOLT);
    bolt.mana_cost = 0;
    let mut fixture = dbc_rows(TestMap::new().with_spells([bolt, nuke(MANA_BOLT)]));
    let caster = mage(&mut fixture, &[]);
    let spawn_mob = |fixture: &mut TestMap| {
        fixture.spawn_creature(|creature| {
            creature.position.x = 10.0;
            creature.health = 100_000;
            creature.max_health = 100_000;
        })
    };
    let struck = |fixture: &mut TestMap, mob: ObjectGuid| match fixture.map().sim.map.get(mob) {
        Some(Entity::Creature(creature)) => creature.health < creature.max_health,
        _ => false,
    };
    let trigger = |fixture: &mut TestMap, spell: u32, mob: ObjectGuid| {
        fixture.map().sim.cast.ignore_hit_calculation = true;
        cast_state::cast_triggered_at_unit(fixture.map(), caster, spell, mob)
    };

    let mob = spawn_mob(&mut fixture);
    let start = Instant::now();
    assert!(
        trigger(&mut fixture, BOLT, mob),
        "the triggered cast starts"
    );
    assert!(!struck(&mut fixture, mob), "it does not land at once");
    assert!(
        !fixture.map().sim.cast.pending.contains_key(&caster),
        "and holds no cast bar"
    );
    assert!(
        !fixture
            .sent_opcodes(caster)
            .contains(&wire::opcodes::SMSG_SPELL_START),
        "nor announces one"
    );
    complete(&mut fixture, start + Duration::from_secs(1));
    assert!(
        !struck(&mut fixture, mob),
        "a second in, it is still on its way"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        struck(&mut fixture, mob),
        "it lands once its three seconds have run"
    );
    assert!(fixture.map().sim.cast.delayed_triggered.is_empty());

    let mob = spawn_mob(&mut fixture);
    assert!(trigger(&mut fixture, MANA_BOLT, mob));
    assert!(
        struck(&mut fixture, mob),
        "a spell costing mana has a redundant cast time and lands at once"
    );

    let mob = spawn_mob(&mut fixture);
    fixture.map().sim.cast.next_instant_cast = true;
    assert!(trigger(&mut fixture, BOLT, mob));
    assert!(
        struck(&mut fixture, mob),
        "TRIGGERED_INSTANT_CAST lands it at once"
    );

    // A target that dies on the way still takes it.
    let mob = spawn_mob(&mut fixture);
    let start = Instant::now();
    assert!(trigger(&mut fixture, BOLT, mob));
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(mob) {
        creature.health = 0;
    }
    complete(&mut fixture, start + Duration::from_secs(1));
    assert_eq!(
        fixture.map().sim.cast.delayed_triggered.len(),
        1,
        "a dead target does not cancel a triggered cast"
    );
    fixture.map().sim.cast.delayed_triggered.clear();

    // A target that vanishes cancels it.
    let mob = spawn_mob(&mut fixture);
    let start = Instant::now();
    assert!(trigger(&mut fixture, BOLT, mob));
    let _ = fixture.map().sim.map.remove(mob);
    let _ = fixture.drain_packets(caster);
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        fixture.map().sim.cast.delayed_triggered.is_empty(),
        "the cast whose target is gone is dropped"
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::INTERRUPTED.get()),
        "and its caster is told it was interrupted"
    );
}

/// A triggered cast with a cast time is checked twice, as upstream's `Spell` is: `CheckCast(true)`
/// when it starts and `CheckCast(false)` when it lands. The landing pass carries the arms only a
/// non-strict check has — here the open-lock arm's in-use refusal: a triggered Opening started at
/// a free chest that another player begins looting while it is on its way is refused
/// `CHEST_IN_USE` when it lands. The port re-ran the strict start check at the landing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3565, `cast()`) → `Spell::cast`
/// (:3201, `CheckCast(false)`) → `Spell::CheckCast` (:5559-5564)
#[tokio::test]
async fn a_triggered_timed_cast_lands_through_the_non_strict_check() {
    /// `SPELL_EFFECT_OPEN_LOCK`.
    const EFFECT_OPEN_LOCK: i32 = 33;
    /// `LOCKTYPE_OPEN`.
    const LOCKTYPE_OPEN: i32 = 5;
    const OPENING: u32 = 70_060;
    const LOCK: u32 = 70_061;
    let mut opening = spell(OPENING);
    opening.effect = [EFFECT_OPEN_LOCK, 0, 0];
    opening.misc_value = [LOCKTYPE_OPEN, 0, 0];
    opening.casting_time_index = CAST_3S;
    let mut fixture = TestMap::new().with_spells([opening]).with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_lock(LOCK, 5, 0);
    });
    let caster = mage(&mut fixture, &[]);
    let chest = fixture.spawn_gameobject(|object| {
        object.go_type = crate::entities::go_type::CHEST;
        object.data[0] = LOCK;
    });
    let start = Instant::now();
    assert!(
        cast_state::cast_triggered_at_unit(fixture.map(), caster, OPENING, chest),
        "the triggered Opening starts at the free chest"
    );
    assert_eq!(
        fixture.map().sim.cast.delayed_triggered.len(),
        1,
        "and waits out its cast time"
    );
    let looter = fixture.spawn_player(|_| {});
    fixture.map().sim.loot_state.looting.insert(looter, chest);
    let _ = fixture.drain_packets(caster);

    // Act
    complete(&mut fixture, start + Duration::from_secs(4));

    // Assert
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::CHEST_IN_USE.get()),
        "the landing's non-strict check finds the chest in use"
    );
}

/// The completion re-check measures in 3D like the start does: a target that stayed 20 yards away
/// on the map but climbed 30 yards up is 36 yards off, past the 30-yard range and its 3-yard
/// tolerance, so the bar fails `OUT_OF_RANGE`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6241,
/// `GetDistance(target, true, DIST_CALC_NONE)`)
#[tokio::test]
async fn the_completion_range_check_is_three_dimensional() {
    const FROSTBOLT: u32 = 116;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(FROSTBOLT)]));
    let caster = mage(&mut fixture, &[FROSTBOLT]);
    let climber = fixture.spawn_creature(|creature| {
        creature.position.x = 20.0;
        creature.health = 1000;
        creature.max_health = 1000;
    });
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(climber)));
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(climber) {
        creature.position.z = 30.0;
    }
    let _ = fixture.drain_packets(caster);
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::OUT_OF_RANGE.get()),
        "20 across and 30 up is past range"
    );
    assert_eq!(mana(&mut fixture, caster), 1000, "and takes no mana");
}

/// A moving player may not start food or drink (`AuraInterruptFlags` carrying
/// `STANDING_CANCELS`) nor an auto-repeat spell — `SPELL_FAILED_MOVING` — while any other spell
/// is not held; standing still, the drink is taken.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4740-4747)
#[tokio::test]
async fn a_moving_player_may_not_start_a_drink_or_an_auto_repeat() {
    /// `AURA_INTERRUPT_FLAG_STANDING_CANCELS`. upstream: SpellAuraDefines.h.
    const STANDING_CANCELS: u32 = 0x0004_0000;
    const DRINK: u32 = 1_133;
    const AUTO_SHOT: u32 = 75;
    const SHIELD: u32 = 17;
    let drink = self_aura(DRINK, STANDING_CANCELS);
    let mut auto_shot = spell(AUTO_SHOT);
    auto_shot.effect = [EFFECT_DUMMY, 0, 0];
    auto_shot.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    auto_shot.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    let shield = self_aura(SHIELD, 0);
    let mut fixture = dbc_rows(TestMap::new().with_spells([drink, auto_shot, shield]));
    let caster = mage(&mut fixture, &[DRINK, AUTO_SHOT, SHIELD]);
    let set_flags = |fixture: &mut TestMap, flags: u32| {
        fixture.map().sim.movement_info.insert(
            caster,
            wire::MovementInfo {
                flags,
                ..wire::MovementInfo::default()
            },
        );
    };
    set_flags(&mut fixture, wire::MOVEFLAG_FORWARD);
    let _ = fixture.drain_packets(caster);

    assert!(!cast(&mut fixture, caster, DRINK, None));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::MOVING.get())
    );
    assert!(!cast(&mut fixture, caster, AUTO_SHOT, None));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::MOVING.get())
    );
    assert!(
        cast(&mut fixture, caster, SHIELD, None),
        "a spell that does not mind movement is cast on the run"
    );

    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    set_flags(&mut fixture, 0);
    assert!(
        cast(&mut fixture, caster, DRINK, None),
        "standing still, the drink is taken"
    );
}

/// `Spell.MaxTargetLevel`: Mind Soothe rank 1 (453, `maxtargetlevel` 40) is refused `HIGHLEVEL` on
/// a level-50 creature and works on a level-40 one; a cast that reaches the level-50 one anyway
/// (triggered) passes it by.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5030-5031) and
/// `Spell::CheckTarget` (:7074-7075)
#[tokio::test]
async fn a_target_above_the_spells_max_target_level_is_refused() {
    const MIND_SOOTHE: u32 = 453;
    let mut soothe = spell(MIND_SOOTHE);
    soothe.effect = [EFFECT_APPLY_AURA, 0, 0];
    soothe.apply_aura = [AURA_DUMMY, 0, 0];
    soothe.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    soothe.max_target_level = 40;
    let mut fixture = dbc_rows(TestMap::new().with_spells([soothe]));
    let priest = mage(&mut fixture, &[MIND_SOOTHE]);
    let mob = |fixture: &mut TestMap, level: u8| {
        fixture.spawn_creature(|creature| {
            creature.level = level;
            creature.max_health = 1000;
            creature.health = 1000;
        })
    };
    let elite = mob(&mut fixture, 50);
    let capped = mob(&mut fixture, 40);
    let _ = fixture.drain_packets(priest);

    assert!(!cast(&mut fixture, priest, MIND_SOOTHE, Some(elite)));
    assert_eq!(
        last_failure(&mut fixture, priest),
        Some(Reason::HIGHLEVEL.get()),
        "level 50 is above the rank's cap of 40"
    );
    assert!(
        cast(&mut fixture, priest, MIND_SOOTHE, Some(capped)),
        "level 40 is at the cap"
    );

    cast_state::execute_cast(
        fixture.map(),
        priest,
        MIND_SOOTHE,
        elite,
        0,
        None,
        None,
        true,
    );
    assert!(
        !has_aura(&mut fixture, elite, MIND_SOOTHE),
        "CheckTarget drops the over-level unit"
    );
}

/// `SPELL_ATTR_EX2_CANNOT_CAST_ON_TAPPED` (Polymorph, Mind Control, Enslave Demon): a player may
/// not cast it on a creature somebody outside his group has tapped — `CANT_CAST_ON_TAPPED` — but
/// may on an untapped one or on his own group's tap. A cast that reaches such a creature anyway
/// (triggered) passes it by.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4862-4866) and
/// `Spell::CheckTarget` (:6978-6985) over classic/src/game/Entities/Creature.cpp
/// `Creature::IsTappedBy`
#[tokio::test]
async fn a_cannot_cast_on_tapped_spell_spares_someone_elses_tap() {
    const POLYMORPH: u32 = 118;
    /// `SPELL_ATTR_EX2_CANNOT_CAST_ON_TAPPED`. upstream: SpellDefines.h:108.
    const CANNOT_CAST_ON_TAPPED: u32 = 0x0000_0040;
    let mut polymorph = spell(POLYMORPH);
    polymorph.effect = [EFFECT_APPLY_AURA, 0, 0];
    polymorph.apply_aura = [AURA_DUMMY, 0, 0];
    polymorph.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    polymorph.attributes_ex2 = CANNOT_CAST_ON_TAPPED;
    let mut fixture = dbc_rows(TestMap::new().with_spells([polymorph]));
    let caster = mage(&mut fixture, &[POLYMORPH]);
    let stranger = fixture.spawn_player(|_| {});
    let friend = fixture.spawn_player(|_| {});
    fixture.map().sim.group_rosters.insert(friend, vec![caster]);
    let mob = |fixture: &mut TestMap, tapper: Option<ObjectGuid>| {
        fixture.spawn_creature(|creature| {
            creature.max_health = 1000;
            creature.health = 1000;
            creature.tapper = tapper;
        })
    };
    let theirs = mob(&mut fixture, Some(stranger));
    let ours = mob(&mut fixture, Some(friend));
    let free = mob(&mut fixture, None);
    let _ = fixture.drain_packets(caster);

    assert!(!cast(&mut fixture, caster, POLYMORPH, Some(theirs)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::CANT_CAST_ON_TAPPED.get()),
        "a stranger's tap is off limits"
    );
    assert!(
        cast(&mut fixture, caster, POLYMORPH, Some(ours)),
        "the group's own tap is fair game"
    );
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(
        cast(&mut fixture, caster, POLYMORPH, Some(free)),
        "an untapped creature is fair game"
    );

    // The per-target filter: a triggered cast at the stranger's tap lands nothing.
    cast_state::execute_cast(
        fixture.map(),
        caster,
        POLYMORPH,
        theirs,
        0,
        None,
        None,
        true,
    );
    assert!(
        !has_aura(&mut fixture, theirs, POLYMORPH),
        "CheckTarget drops the stranger's tap"
    );
}

/// `Spell.TargetCreatureType`: a spell masked to some creature types is refused on a unit of
/// another — Polymorph (humanoid | beast | critter) on an undead is `BAD_TARGETS`, a demon-and-
/// undead spell on a player is `TARGET_IS_PLAYER` — and a spell that reaches such a unit anyway
/// (Holy Wrath's area sweep) passes it by.
///
/// Live: Polymorph 118 `targetcreaturetype = 193`; Holy Wrath 2812 `= 36`. `CreatureType` 6 is
/// undead (mask 32), 7 humanoid (mask 64).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4914-4922),
/// `Spell::CheckTarget` (:6936-6943), `Spell::CheckTargetCreatureType` (:6908-6923)
#[tokio::test]
async fn the_creature_type_mask_gates_the_target_and_the_sweep() {
    const POLYMORPH: u32 = 118;
    const HOLY_WRATH: u32 = 2812;
    const CREATURE_TYPE_UNDEAD: u8 = 6;
    const CREATURE_TYPE_HUMANOID: u8 = 7;
    let mut polymorph = spell(POLYMORPH);
    polymorph.effect = [EFFECT_APPLY_AURA, 0, 0];
    polymorph.apply_aura = [AURA_DUMMY, 0, 0];
    polymorph.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    polymorph.target_creature_type = 193;
    let mut wrath = nuke(HOLY_WRATH);
    wrath.casting_time_index = 0;
    wrath.mana_cost = 0;
    wrath.target_creature_type = 36;
    let mut fixture = dbc_rows(TestMap::new().with_spells([polymorph, wrath]));
    let caster = mage(&mut fixture, &[POLYMORPH, HOLY_WRATH]);
    let undead = fixture.spawn_creature(|creature| {
        creature.creature_type = CREATURE_TYPE_UNDEAD;
        creature.max_health = 1000;
        creature.health = 1000;
    });
    let humanoid = fixture.spawn_creature(|creature| {
        creature.creature_type = CREATURE_TYPE_HUMANOID;
        creature.max_health = 1000;
        creature.health = 1000;
    });
    let player = fixture.spawn_player(|_| {});
    let _ = fixture.drain_packets(caster);

    assert!(!cast(&mut fixture, caster, POLYMORPH, Some(undead)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "no sheeping the undead"
    );
    assert!(
        cast(&mut fixture, caster, POLYMORPH, Some(humanoid)),
        "a humanoid is in the mask"
    );
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(!cast(&mut fixture, caster, HOLY_WRATH, Some(player)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::TARGET_IS_PLAYER.get()),
        "a player outside the mask is TARGET_IS_PLAYER"
    );

    // The per-target filter: the same holy damage, reaching a humanoid and an undead the way a
    // triggered or swept cast does, lands on the undead alone.
    let health = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Creature(creature)) => creature.health,
        _ => 0,
    };
    cast_state::execute_cast(
        fixture.map(),
        caster,
        HOLY_WRATH,
        humanoid,
        0,
        None,
        None,
        true,
    );
    cast_state::execute_cast(
        fixture.map(),
        caster,
        HOLY_WRATH,
        undead,
        0,
        None,
        None,
        true,
    );
    assert_eq!(
        health(&mut fixture, humanoid),
        1000,
        "the humanoid is passed by"
    );
    assert!(health(&mut fixture, undead) < 1000, "the undead is struck");
}

/// `SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS`: Sap is refused on a mob that is already fighting someone
/// (`TARGET_AFFECTING_COMBAT`), and admitted on one that is not.
///
/// Live: Sap 6770 `attributesex = 0x08040100`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4946-4948)
#[tokio::test]
async fn sap_is_refused_on_a_target_already_in_combat() {
    const SAP: u32 = 6770;
    let mut sap = spell(SAP);
    sap.effect = [EFFECT_APPLY_AURA, 0, 0];
    sap.apply_aura = [AURA_DUMMY, 0, 0];
    sap.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    sap.attributes_ex = 0x0804_0100;
    let mut fixture = TestMap::new().with_spells([sap]);
    let rogue = fixture.spawn_player(|player| {
        player.class = 4;
        player.spells.push(SAP);
    });
    let tank = fixture.spawn_player(|_| {});
    let fighting = fixture.spawn_creature(|_| {});
    let idle = fixture.spawn_creature(|_| {});
    fixture.map().begin_attack(fighting, tank, Instant::now());
    let _ = fixture.drain_packets(rogue);

    assert!(!cast(&mut fixture, rogue, SAP, Some(fighting)));
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::TARGET_AFFECTING_COMBAT.get()),
        "an engaged mob cannot be sapped"
    );
    assert!(
        cast(&mut fixture, rogue, SAP, Some(idle)),
        "a peaceful one can"
    );
}

/// Gouge needs the rogue in the victim's FRONT: from behind it is `NOT_INFRONT`, face to face it
/// goes. The gate is keyed on Gouge's exact `Attributes` word.
///
/// Live: Gouge 11286 `attributes = 1376272` (`0x150010`), and only the five rogue ranks and three
/// NPC copies carry it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4941-4943) over
/// classic/src/game/Entities/Object.cpp `WorldObject::IsFacingTargetsFront` (:1546)
#[tokio::test]
async fn gouge_is_refused_from_behind() {
    const GOUGE: u32 = 11_286;
    let mut gouge = spell(GOUGE);
    gouge.effect = [EFFECT_APPLY_AURA, 0, 0];
    gouge.apply_aura = [AURA_DUMMY, 0, 0];
    gouge.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    gouge.attributes = 0x0015_0010;
    gouge.range_index = RANGE_30;
    let mut fixture = dbc_rows(TestMap::new().with_spells([gouge]));
    // The victim faces +x.
    let victim = fixture.spawn_creature(|creature| creature.position.orientation = 0.0);
    let rogue = fixture.spawn_player(|player| {
        player.class = 4;
        player.spells.push(GOUGE);
    });
    let place = |fixture: &mut TestMap, x: f32, orientation: f32| {
        if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(rogue) {
            player.position.x = x;
            player.position.orientation = orientation;
        }
        let _ = fixture.drain_packets(rogue);
    };

    // Behind the victim, facing its back.
    place(&mut fixture, -2.0, 0.0);
    assert!(!cast(&mut fixture, rogue, GOUGE, Some(victim)));
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::NOT_INFRONT.get()),
        "SPELL_FAILED_NOT_INFRONT"
    );

    // In front of the victim, facing it.
    place(&mut fixture, 2.0, std::f32::consts::PI);
    let went = cast(&mut fixture, rogue, GOUGE, Some(victim));
    let why = last_failure(&mut fixture, rogue);
    assert!(went, "face to face, Gouge goes ({why:?})");
}

/// A rooted warrior cannot Charge or Intercept: `SPELL_FAILED_ROOTED`. Unrooted, the same charge
/// is admitted (on a map with no navmesh the route probe has nothing to refuse).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5475-5478)
#[tokio::test]
async fn a_rooted_warrior_cannot_charge() {
    const INTERCEPT: u32 = 20_252;
    const FROST_NOVA: u32 = 122;
    let mut intercept = spell(INTERCEPT);
    intercept.effect = [EFFECT_CHARGE, 0, 0];
    intercept.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    intercept.range_index = RANGE_30;
    let mut nova = spell(FROST_NOVA);
    nova.effect = [EFFECT_APPLY_AURA, 0, 0];
    nova.apply_aura = [auras::AURA_MOD_ROOT, 0, 0];
    nova.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = dbc_rows(TestMap::new().with_spells([intercept, nova]));
    let warrior = fixture.spawn_player(|player| player.spells.push(INTERCEPT));
    let mage = fixture.spawn_creature(|creature| creature.position.x = 15.0);
    aura_state::add_aura(fixture.map(), warrior, FROST_NOVA);
    let _ = fixture.drain_packets(warrior);

    assert!(!cast(&mut fixture, warrior, INTERCEPT, Some(mage)));
    assert_eq!(
        last_failure(&mut fixture, warrior),
        Some(Reason::ROOTED.get()),
        "SPELL_FAILED_ROOTED"
    );

    aura_state::remove_aura(fixture.map(), warrior, FROST_NOVA);
    assert!(
        cast(&mut fixture, warrior, INTERCEPT, Some(mage)),
        "free of the root, the charge goes"
    );
}

/// A charge at a target on a ledge with no way up is admitted: the caster's `PathFinder` gives a
/// partial route to the ledge's foot (`PATHFIND_INCOMPLETE`), and only `PATHFIND_NOPATH` refuses a
/// charge. The complete-only route query answered no route at all, and refused it as NOPATH.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5490-5496)
#[tokio::test]
async fn a_charge_at_a_target_on_a_ledge_is_admitted_on_the_partial_route() {
    use super::harness::terrain;
    const INTERCEPT: u32 = 20_252;
    let mut intercept = spell(INTERCEPT);
    intercept.effect = [EFFECT_CHARGE, 0, 0];
    intercept.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    intercept.range_index = RANGE_30;
    let mut fixture = dbc_rows(
        TestMap::new()
            .with_terrain_navmesh(&[terrain::plain_and_hill()])
            .with_spells([intercept]),
    );
    let warrior = fixture.spawn_player(|player| {
        player.spells.push(INTERCEPT);
        (player.position.x, player.position.y, player.position.z) = (-40.0, -23.0, 0.0);
    });
    let mage = fixture.spawn_creature(|creature| {
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::LEDGE;
    });
    let _ = fixture.drain_packets(warrior);

    let went = cast(&mut fixture, warrior, INTERCEPT, Some(mage));
    let why = last_failure(&mut fixture, warrior);
    assert!(went, "the partial route admits the charge ({why:?})");
}

/// A peaceful spell (a mount) is refused while the caster is in combat — hit by a mob, with no
/// swing of its own — and a mount bar already up is broken the moment combat starts.
///
/// Live: Brown Horse 458 `attributes = 269582608` (has `0x10000000`), `castingtimeindex 14`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4706-4707) and
/// classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7955-7959)
#[tokio::test]
async fn a_mount_is_refused_in_combat_and_broken_by_it() {
    const BROWN_HORSE: u32 = 458;
    let mut horse = self_aura(BROWN_HORSE, 0);
    horse.attributes = 0x1000_0000;
    horse.casting_time_index = CAST_3S;
    let mut fixture = dbc_rows(TestMap::new().with_spells([horse]));
    let rider = fixture.spawn_player(|player| player.spells.push(BROWN_HORSE));
    let mob = fixture.spawn_creature(|_| {});
    let now = Instant::now();

    // Mid-cast, a mob's first hit puts the rider in combat: the bar breaks.
    assert!(cast(&mut fixture, rider, BROWN_HORSE, None));
    fixture.map().arm_combat_for_attack(mob, rider, now);
    assert!(
        !fixture.map().sim.cast.pending.contains_key(&rider),
        "entering combat interrupts the mount cast"
    );

    // Still in combat (and not swinging): the mount is refused outright.
    assert!(!fixture.map().sim.melee.state.contains_key(&rider));
    fixture.map().sim.cooldown_state.gcd_ready.remove(&rider);
    let _ = fixture.drain_packets(rider);
    assert!(!cast(&mut fixture, rider, BROWN_HORSE, None));
    assert_eq!(
        last_failure(&mut fixture, rider),
        Some(Reason::AFFECTING_COMBAT.get()),
        "SPELL_FAILED_AFFECTING_COMBAT"
    );
}

/// Casting ends the caster's `AURA_INTERRUPT_FLAG_ACTION` auras when the bar STARTS (Feign Death,
/// Shadowmeld) and its `ACTION_LATE` auras once the cast has gone off (Lesser Invisibility). A
/// spell flagged `NOT_AN_ACTION` ends neither; an `ALLOW_WHILE_STEALTHED` cast keeps a
/// stealth-dispel aura; a triggered cast touches nothing.
///
/// Live: Feign Death 5384 `aurainterruptflags = 15420` (has `0x4`); Lesser Invisibility 3680
/// `= 80899` (has `0x10000`, not `0x4`); Shadowmeld 20580 `dispel = 5`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3039-3046), `Spell::cast`
/// (:3287-3288) and classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasOnCast` (:5253-5277)
#[tokio::test]
async fn a_cast_ends_feign_death_at_its_start_and_invisibility_once_it_goes_off() {
    const FEIGN_DEATH: u32 = 5384;
    const LESSER_INVISIBILITY: u32 = 3680;
    const SHADOWMELD: u32 = 20_580;
    const FROSTBOLT: u32 = 116;
    const SAP: u32 = 6770;
    const QUIET: u32 = 70_001;
    let mut shadowmeld = self_aura(SHADOWMELD, 0x4);
    shadowmeld.dispel = 5;
    let mut sap = self_aura(SAP, 0);
    sap.attributes_ex = spells::SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED;
    let mut quiet = self_aura(QUIET, 0);
    quiet.attributes_ex2 = spells::SPELL_ATTR_EX2_NOT_AN_ACTION;
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        self_aura(FEIGN_DEATH, 15_420),
        self_aura(LESSER_INVISIBILITY, 80_899),
        shadowmeld,
        // Free: every aura added or removed here re-derives the fixture mage's stats, which would
        // otherwise empty the pool the completion re-check prices the cast against.
        SpellTemplate {
            mana_cost: 0,
            ..nuke(FROSTBOLT)
        },
        sap,
        quiet,
    ]));
    let caster = mage(&mut fixture, &[FROSTBOLT, SAP, QUIET]);
    let mob = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.max_health = 100_000;
        creature.health = 100_000;
    });
    for aura in [FEIGN_DEATH, LESSER_INVISIBILITY, SHADOWMELD] {
        aura_state::add_aura(fixture.map(), caster, aura);
    }

    // A NOT_AN_ACTION cast ends nothing; a stealth-safe one keeps the stealth-dispel aura.
    assert!(cast(&mut fixture, caster, QUIET, None));
    assert!(has_aura(&mut fixture, caster, FEIGN_DEATH));
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, SAP, None));
    assert!(
        has_aura(&mut fixture, caster, SHADOWMELD),
        "ALLOW_WHILE_STEALTHED spares a DISPEL_STEALTH aura"
    );
    assert!(
        !has_aura(&mut fixture, caster, FEIGN_DEATH),
        "but not Feign Death"
    );

    assert!(
        !has_aura(&mut fixture, caster, LESSER_INVISIBILITY),
        "the instant Sap went off, so ACTION_LATE ended Lesser Invisibility"
    );

    // A triggered cast ends nothing.
    aura_state::add_aura(fixture.map(), caster, FEIGN_DEATH);
    aura_state::add_aura(fixture.map(), caster, LESSER_INVISIBILITY);
    cast_state::execute_cast(fixture.map(), caster, FROSTBOLT, mob, 0, None, None, true);
    assert!(has_aura(&mut fixture, caster, FEIGN_DEATH));
    assert!(has_aura(&mut fixture, caster, LESSER_INVISIBILITY));

    // A timed cast: ACTION goes when the bar starts, ACTION_LATE when the cast goes off.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    refill(&mut fixture, caster);
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, FROSTBOLT, Some(mob)));
    assert!(
        !has_aura(&mut fixture, caster, FEIGN_DEATH),
        "Feign Death ends as the bar appears"
    );
    assert!(
        !has_aura(&mut fixture, caster, SHADOWMELD),
        "and so does Shadowmeld"
    );
    assert!(
        has_aura(&mut fixture, caster, LESSER_INVISIBILITY),
        "ACTION_LATE holds while the bar is up"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "the Frostbolt went off"
    );
    assert!(
        !has_aura(&mut fixture, caster, LESSER_INVISIBILITY),
        "and ends once the cast goes off"
    );
}

/// A bandage leaves Recently Bandaged (11196) on whoever it lands on, and a second bandage on them
/// inside that minute is refused `TARGET_AURASTATE` — the debuff is the only bandage limiter.
///
/// Live: Heavy Runecloth Bandage's First Aid 18610 is `spellfamilyname 0`, `mechanic 16`; 11196 is
/// `effect 6`, aura 77 (`MECHANIC_IMMUNITY`), `misc 16`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3213-3217 —
/// `AddPrecastSpell(11196)`), `Spell::CastPreCastSpells` (:4661) and `Spell::CheckCast`
/// (:4925-4927)
#[tokio::test]
async fn a_bandage_leaves_recently_bandaged_and_a_second_is_refused() {
    const FIRST_AID: u32 = 18_610;
    const RECENTLY_BANDAGED: u32 = 11_196;
    /// `SPELL_AURA_PERIODIC_HEAL`.
    const AURA_PERIODIC_HEAL: u32 = 8;
    /// `SPELL_AURA_MECHANIC_IMMUNITY`.
    const AURA_MECHANIC_IMMUNITY: u32 = 77;
    const MECHANIC_BANDAGE: u32 = 16;
    let mut bandage = spell(FIRST_AID);
    bandage.effect = [EFFECT_APPLY_AURA, 0, 0];
    bandage.apply_aura = [AURA_PERIODIC_HEAL, 0, 0];
    bandage.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    bandage.mechanic = MECHANIC_BANDAGE;
    bandage.base_points = [99, 0, 0];
    bandage.base_dice = [1, 0, 0];
    bandage.die_sides = [1, 0, 0];
    let mut recently = spell(RECENTLY_BANDAGED);
    recently.effect = [EFFECT_APPLY_AURA, 0, 0];
    recently.apply_aura = [AURA_MECHANIC_IMMUNITY, 0, 0];
    recently.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    recently.misc_value = [16, 0, 0];
    recently.attributes = 0x2400_0000;
    let mut fixture = TestMap::new().with_spells([bandage, recently]);
    let medic = fixture.spawn_player(|player| player.spells.push(FIRST_AID));

    assert!(cast(&mut fixture, medic, FIRST_AID, Some(medic)));
    assert!(
        has_aura(&mut fixture, medic, RECENTLY_BANDAGED),
        "the bandage leaves Recently Bandaged"
    );

    fixture.map().sim.cooldown_state.gcd_ready.remove(&medic);
    let _ = fixture.drain_packets(medic);
    assert!(!cast(&mut fixture, medic, FIRST_AID, Some(medic)));
    assert_eq!(
        last_failure(&mut fixture, medic),
        Some(Reason::TARGET_AURASTATE.get()),
        "a second bandage inside the minute is refused"
    );
}

/// The cast-time pipeline's last step, the caster's speed: Curse of Tongues (-50 casting speed)
/// stretches a 3.0 s spell to 4.5 s, Mind Quickening (+33) divides it to 2255 ms rather than
/// subtracting a third, and an ABILITY ignores both. The standard GCD reads the same multiplier:
/// +33 is 1500 → 1127.
///
/// Live: Curse of Tongues 1714 aura 65 `basepoints -51`; Mind Quickening 23723 aura 65 `+32`.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:155-158),
/// classic/src/game/Entities/Unit.cpp `Unit::ApplyCastTimePercentMod` (:10493-10499),
/// classic/src/game/Entities/Player.cpp `Player::AddGCD`
#[tokio::test]
async fn casting_speed_auras_scale_cast_times_by_division_and_spare_abilities() {
    const FROSTBOLT: u32 = 116;
    const STRIKE: u32 = 70_002;
    const CURSE_OF_TONGUES: u32 = 1714;
    const MIND_QUICKENING: u32 = 23_723;
    /// `SPELL_AURA_MOD_CASTING_SPEED_NOT_STACK`.
    const AURA_MOD_CASTING_SPEED: u32 = 65;
    let speed = |id: u32, base_points: i32| {
        let mut aura = self_aura(id, 0);
        aura.apply_aura = [AURA_MOD_CASTING_SPEED, 0, 0];
        aura.base_points = [base_points, 0, 0];
        aura.base_dice = [1, 0, 0];
        aura.die_sides = [1, 0, 0];
        aura
    };
    let mut frostbolt = nuke(FROSTBOLT);
    frostbolt.start_recovery_category = 133;
    frostbolt.start_recovery_time = 1500;
    let mut strike = nuke(STRIKE);
    strike.attributes = spells::SPELL_ATTR_IS_ABILITY;
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        frostbolt,
        strike,
        speed(CURSE_OF_TONGUES, -51),
        speed(MIND_QUICKENING, 32),
    ]));
    let mob = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.max_health = 100_000;
        creature.health = 100_000;
    });
    let cast_ms = |fixture: &mut TestMap, aura: u32, spell: u32| {
        let caster = mage(fixture, &[spell]);
        aura_state::add_aura(fixture.map(), caster, aura);
        refill(fixture, caster);
        let started = Instant::now();
        assert!(cast(fixture, caster, spell, Some(mob)), "the cast starts");
        let gcd = fixture
            .map()
            .sim
            .cooldown_state
            .gcd_ready
            .get(&caster)
            .map(|&ready| ready.saturating_duration_since(started).as_millis());
        (
            fixture
                .map()
                .sim
                .cast
                .pending
                .get(&caster)
                .map(|cast| cast.cast_ms),
            gcd,
        )
    };

    assert_eq!(
        cast_ms(&mut fixture, CURSE_OF_TONGUES, FROSTBOLT).0,
        Some(4500),
        "Curse of Tongues: 3000 × 1.5"
    );
    let (quick_cast, quick_gcd) = cast_ms(&mut fixture, MIND_QUICKENING, FROSTBOLT);
    assert_eq!(quick_cast, Some(2255), "Mind Quickening: 3000 × 100/133");
    assert!(
        quick_gcd.is_some_and(|gcd| (1126..=1127).contains(&gcd)),
        "the GCD divides the same way: 1500 × 100/133 = 1127, got {quick_gcd:?}"
    );
    assert_eq!(
        cast_ms(&mut fixture, CURSE_OF_TONGUES, STRIKE).0,
        Some(3000),
        "an ability ignores casting speed"
    );
}

/// A ranged-slot spell that is not auto-repeat winds up an extra half second — Multi-Shot is not
/// instant, Aimed Shot is 3.5 s — and a ranged-slot ABILITY scales by ranged attack speed instead
/// of casting speed (Rapid Fire's +40% makes Aimed Shot 2.5 s).
///
/// Live: Multi-Shot 2643 `attributes 0x10002`, `castingtimeindex 1` (0 ms); Aimed Shot 19434
/// `attributes 0x410012` (`IS_ABILITY`), `castingtimeindex 14` (3000 ms).
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:147-149, :158-161)
#[tokio::test]
async fn ranged_slot_spells_wind_up_half_a_second_and_aimed_shot_follows_ranged_haste() {
    const MULTI_SHOT: u32 = 2643;
    const AIMED_SHOT: u32 = 19_434;
    const RAPID_FIRE: u32 = 3045;
    /// `SPELL_AURA_MOD_RANGED_HASTE`.
    const AURA_MOD_RANGED_HASTE: u32 = 140;
    let mut multi = nuke(MULTI_SHOT);
    multi.attributes = 0x0001_0002;
    multi.casting_time_index = CAST_INSTANT;
    multi.mana_cost = 0;
    let mut aimed = nuke(AIMED_SHOT);
    aimed.attributes = 0x0041_0012;
    aimed.mana_cost = 0;
    let mut rapid = self_aura(RAPID_FIRE, 0);
    rapid.apply_aura = [AURA_MOD_RANGED_HASTE, 0, 0];
    rapid.base_points = [39, 0, 0];
    rapid.base_dice = [1, 0, 0];
    rapid.die_sides = [1, 0, 0];
    let mut fixture = TestMap::new()
        .with_spells([multi, aimed, rapid])
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_INSTANT, 0);
            dbc.push_spell_cast_time(CAST_3S, 3000);
            dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        });
    let mob = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.max_health = 100_000;
        creature.health = 100_000;
    });
    let cast_ms = |fixture: &mut TestMap, spell: u32, hasted: bool| {
        let hunter = fixture.spawn_player(|player| {
            player.class = 3;
            player.spells.push(spell);
        });
        if hasted {
            aura_state::add_aura(fixture.map(), hunter, RAPID_FIRE);
        }
        let _ = cast(fixture, hunter, spell, Some(mob));
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&hunter)
            .map(|cast| cast.cast_ms)
    };

    assert_eq!(
        cast_ms(&mut fixture, MULTI_SHOT, false),
        Some(500),
        "Multi-Shot winds up half a second"
    );
    assert_eq!(
        cast_ms(&mut fixture, AIMED_SHOT, false),
        Some(3500),
        "Aimed Shot is 3.0 s + 0.5 s"
    );
    assert_eq!(
        cast_ms(&mut fixture, AIMED_SHOT, true),
        Some(2500),
        "Rapid Fire divides it by 1.4"
    );
}

/// Every ranged-attack cast spends ammunition, not only Auto Shot: Arcane Shot costs an arrow.
/// Throw and Shoot Bow (`SPELL_EFFECT_WEAPON_DAMAGE`) are refused outright with nothing to fire —
/// a bow with no arrows is `NO_AMMO` — and a stackable thrown weapon spends one of itself.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3276-3278 `TakeAmmo()`),
/// `Spell::TakeAmmo` (:4406-4434) and `Spell::CheckItems` (:6729-6790)
#[tokio::test]
async fn ranged_casts_spend_ammo_and_need_it() {
    const ARCANE_SHOT: u32 = 3044;
    const SHOOT_BOW: u32 = 2480;
    const THROW: u32 = 2764;
    const ROUGH_ARROW: u32 = 2512;
    const THROWING_DAGGER: u32 = 2947;
    /// `ITEM_CLASS_WEAPON` / `_BOW` / `_THROWN`, `ITEM_CLASS_PROJECTILE` / `_ARROW`,
    /// `INVTYPE_THROWN`.
    const WEAPON: u8 = 2;
    const BOW: u8 = 2;
    const THROWN: u8 = 16;
    const PROJECTILE: u8 = 6;
    const ARROW: u8 = 2;
    const INVTYPE_THROWN: u8 = 25;
    let ranged = |id: u32, effect: i32| {
        let mut shot = nuke(id);
        shot.effect = [effect, 0, 0];
        shot.dmg_class = DAMAGE_CLASS_RANGED;
        shot.casting_time_index = 0;
        shot.mana_cost = 0;
        shot
    };
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        ranged(ARCANE_SHOT, EFFECT_SCHOOL_DAMAGE),
        ranged(SHOOT_BOW, EFFECT_WEAPON_DAMAGE),
        ranged(THROW, EFFECT_WEAPON_DAMAGE),
    ]));
    let mob = fixture.spawn_creature(|creature| {
        creature.position.x = 10.0;
        creature.max_health = 100_000;
        creature.health = 100_000;
    });
    let hunter = fixture.spawn_player(|player| {
        player.class = 3;
        player.spells.extend([ARCANE_SHOT, SHOOT_BOW]);
        let mut bow = OwnedItem::test_dummy(1);
        bow.slot = crate::inventory::SLOT_RANGED;
        bow.item_class = WEAPON;
        bow.item_subclass = BOW;
        player.items.push(bow);
        let mut arrows = stack(2, ROUGH_ARROW, 23, 200);
        arrows.item_class = PROJECTILE;
        arrows.item_subclass = ARROW;
        player.items.push(arrows);
    });
    fixture.map().sim.selected_ammo.insert(hunter, ROUGH_ARROW);

    assert!(cast(&mut fixture, hunter, ARCANE_SHOT, Some(mob)));
    assert_eq!(
        held(&mut fixture, hunter, ROUGH_ARROW).0,
        199,
        "Arcane Shot spends an arrow"
    );

    // Out of arrows: Shoot Bow has nothing to fire.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(hunter) {
        player.items.retain(|item| item.entry != ROUGH_ARROW);
    }
    fixture.map().sim.cooldown_state.gcd_ready.remove(&hunter);
    let _ = fixture.drain_packets(hunter);
    assert!(!cast(&mut fixture, hunter, SHOOT_BOW, Some(mob)));
    assert_eq!(
        last_failure(&mut fixture, hunter),
        Some(Reason::NO_AMMO.get()),
        "SPELL_FAILED_NO_AMMO"
    );

    // A warrior with two stacked throwing daggers throws one of them.
    let warrior = fixture.spawn_player(|player| {
        player.spells.push(THROW);
        let mut daggers = OwnedItem::test_dummy(10);
        daggers.entry = THROWING_DAGGER;
        daggers.slot = crate::inventory::SLOT_RANGED;
        daggers.item_class = WEAPON;
        daggers.item_subclass = THROWN;
        daggers.inventory_type = INVTYPE_THROWN;
        daggers.max_stack = 200;
        daggers.count = 2;
        player.items.push(daggers);
    });
    assert!(cast(&mut fixture, warrior, THROW, Some(mob)));
    assert_eq!(
        held(&mut fixture, warrior, THROWING_DAGGER).0,
        1,
        "Throw spends one dagger off the stack"
    );
}

/// The global cooldown is kept per `StartRecoveryCategory`, and `HasGCD(spell)` reads only the
/// spell's own category: a category-133 cast leaves a category-0 spell (a potion, an item use)
/// castable at once, while another category-133 spell is refused `NOT_READY` until it lapses.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::HasGCD` (:2608-2616) and
/// `WorldObject::AddGCD` (:2599-2606), read by classic/src/game/Spells/Spell.cpp
/// `Spell::CheckCast` (:4689)
#[tokio::test]
async fn the_global_cooldown_blocks_only_its_own_recovery_category() {
    const ARCANE_INTELLECT: u32 = 70_020;
    const POTION: u32 = 70_021;
    const ICE_ARMOR: u32 = 70_022;
    let mut intellect = self_aura(ARCANE_INTELLECT, 0);
    intellect.start_recovery_category = 133;
    intellect.start_recovery_time = 1500;
    let potion = self_aura(POTION, 0);
    let mut armor = self_aura(ICE_ARMOR, 0);
    armor.start_recovery_category = 133;
    armor.start_recovery_time = 1500;
    let mut fixture = dbc_rows(TestMap::new().with_spells([intellect, potion, armor]));
    let caster = mage(&mut fixture, &[ARCANE_INTELLECT, POTION, ICE_ARMOR]);

    assert!(cast(&mut fixture, caster, ARCANE_INTELLECT, Some(caster)));
    let _ = fixture.drain_packets(caster);

    assert!(
        cast(&mut fixture, caster, POTION, Some(caster)),
        "a category-0 spell is not held by the category-133 global cooldown"
    );
    assert!(!cast(&mut fixture, caster, ICE_ARMOR, Some(caster)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::NOT_READY.get()),
        "another category-133 spell is"
    );
}

/// A cooldown started in a `SpellCategory.dbc` category flagged `CooldownIsGlobal` (0x2 — category
/// 351, the wand Shoot's, is the one 1.12 row that carries it) is no category cooldown at all: it
/// becomes the caster's global cooldown, and `IsSpellReady` refuses EVERY spell while it runs — one
/// of another category or of none — not only the spells sharing the category. The same recovery in
/// an unflagged category holds that category alone. Both a player's cast and a creature's AI ask the
/// same readiness.
///
/// upstream: classic/src/game/Entities/Object.cpp `CooldownContainer::AddCooldown` (:3108-3114)
/// and `WorldObject::IsSpellReady` (:2712-2713)
#[tokio::test]
async fn a_cooldown_in_a_global_category_holds_every_spell() {
    const GLOBAL_CATEGORY: u32 = 351;
    const PLAIN_CATEGORY: u32 = 40;
    const SHOOT: u32 = 70_040;
    const ARMOR: u32 = 70_041;
    const STRIKE: u32 = 70_042;
    let with_recovery = |id, category| {
        let mut held = self_aura(id, 0);
        held.category = category;
        held.category_recovery_ms = 5000;
        held
    };
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        with_recovery(SHOOT, GLOBAL_CATEGORY),
        self_aura(ARMOR, 0),
        with_recovery(STRIKE, PLAIN_CATEGORY),
    ]))
    .with_dbc(|dbc| {
        dbc.push_spell_category(GLOBAL_CATEGORY, 0x2);
        dbc.push_spell_category(PLAIN_CATEGORY, 0x1);
    });
    let caster = mage(&mut fixture, &[SHOOT, ARMOR, STRIKE]);
    let mob = fixture.spawn_creature(|_| {});

    assert!(cast(&mut fixture, caster, STRIKE, Some(caster)));
    assert!(
        cast(&mut fixture, caster, ARMOR, Some(caster)),
        "an unflagged category's recovery holds only its own category"
    );
    assert!(cast(&mut fixture, caster, SHOOT, Some(caster)));
    let _ = fixture.drain_packets(caster);
    assert!(
        !cast(&mut fixture, caster, ARMOR, Some(caster)),
        "the global category's recovery holds a spell of no category"
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::NOT_READY.get())
    );

    // A creature's AI reads the same: the flagged category's recovery holds its next spell.
    let now = Instant::now();
    let armor = fixture
        .map()
        .sim
        .spell_store
        .get(ARMOR)
        .cloned()
        .expect("armor template");
    assert!(fixture.map().spell_ready(mob, &armor, None, now));
    fixture.map().start_category_cooldown(
        mob,
        GLOBAL_CATEGORY,
        SHOOT,
        now + Duration::from_secs(5),
        now,
    );
    assert!(
        !fixture.map().spell_ready(mob, &armor, None, now),
        "a creature's global category recovery holds every spell too"
    );
}

/// A spell cooldown recorded by one item does not block the same spell cast from a DIFFERENT item:
/// `IsSpellReady` refuses an item cast only when the record's item id is that item's. A cast from
/// the same item, and a cast with no item at all, are both refused.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2733-2737,
/// `if (!itemProto || itemProto->ItemId == (*itr).second.get()->GetItemId()) return false;`)
#[tokio::test]
async fn a_spell_cooldown_recorded_by_one_item_spares_another() {
    const ITEM_SPELL: u32 = 70_030;
    const FIRST: u32 = 7_301;
    const SECOND: u32 = 7_302;
    let mut item_spell = spell(ITEM_SPELL);
    item_spell.effect = [EFFECT_DUMMY, 0, 0];
    item_spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    item_spell.recovery_time = 60_000;
    let mut fixture = TestMap::new().with_spells([item_spell]);
    // Both items' prototypes name the spell, so each use records its item.
    // upstream: `Player::AddCooldown` (`pickCooldowns`)
    let names_the_spell = || crate::items::ItemUse {
        spells: vec![crate::items::ItemUseSpell {
            index: 0,
            spell: ITEM_SPELL,
            charges: 0,
            cooldown_ms: -1,
            category: 0,
            category_cooldown_ms: -1,
            no_delay: false,
        }],
        ..crate::items::ItemUse::default()
    };
    fixture.map().sim.item_store = std::sync::Arc::new(crate::items::ItemUseStore::from_rows(
        [(FIRST, names_the_spell()), (SECOND, names_the_spell())],
        [],
    ));
    let player = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.push(ITEM_SPELL);
        player.items.push(stack(FIRST, FIRST, 23, 1));
        player.items.push(stack(SECOND, SECOND, 24, 1));
    });
    let used = |counter| {
        Some(ItemCast {
            item: ObjectGuid::from_high_counter(shared::HighGuid::Item, counter),
            base_charges: 0,
        })
    };
    let use_item = |fixture: &mut TestMap, item: Option<ItemCast>| {
        fixture.map().sim.cooldown_state.gcd_ready.clear();
        fixture.map().sim.cooldown_state.gcd_categories.clear();
        begin_cast(fixture.map(), player, ITEM_SPELL, None, item, None, None)
    };

    assert!(use_item(&mut fixture, used(FIRST)), "the first item fires");
    assert!(
        use_item(&mut fixture, used(SECOND)),
        "the cooldown the first item recorded does not hold the second"
    );
    assert!(
        !use_item(&mut fixture, used(SECOND)),
        "the second item's own record holds it"
    );
    assert!(
        !use_item(&mut fixture, None),
        "a cast with no item is held by any record"
    );
}

/// An item cast reads the category its item PROTOTYPE names for the spell — the first of its slots
/// naming it — not the slot the client used, and a slot naming no category keeps the spell's own.
/// Thunder Ale (2686) leaves `spellcategory_1` at 0 while its spell 11007 recovers category 59 for
/// 10 s, and `Player::AddCooldown` records the use under 59. Upstream's `IsSpellReady` reads the
/// slot's 0 and lets the next drink through; here it does not — `UPSTREAM_BUGS.md` (An item cast
/// whose slot names no category ignores its category cooldown). An item whose prototype names its
/// own category reads that one instead of the spell's, and an item whose first slot naming the
/// spell carries no category is held by 59 even when the client used a later slot naming another.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2716-2733),
/// classic/src/game/Entities/Player.cpp `Player::AddCooldown` (:20203-20218)
#[tokio::test]
async fn an_item_slot_naming_no_category_keeps_the_spells_category_cooldown() {
    const ALE_SPELL: u32 = 11_007;
    const ALE: u32 = 2686;
    const OWN_CATEGORY_ITEM: u32 = 2687;
    const TWO_SLOT_ITEM: u32 = 2688;
    const ALE_CATEGORY: u32 = 59;
    const SLOT_CATEGORY: u32 = 4;
    let mut ale = spell(ALE_SPELL);
    ale.effect = [EFFECT_DUMMY, 0, 0];
    ale.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    ale.category = ALE_CATEGORY;
    ale.category_recovery_ms = 10_000;
    let mut fixture = TestMap::new().with_spells([ale]);
    let slot = |index, category| crate::items::ItemUseSpell {
        index,
        spell: ALE_SPELL,
        charges: -1,
        cooldown_ms: -1,
        category,
        category_cooldown_ms: -1,
        no_delay: false,
    };
    let prototype = |spells| crate::items::ItemUse {
        spells,
        ..crate::items::ItemUse::default()
    };
    fixture.map().sim.item_store = std::sync::Arc::new(crate::items::ItemUseStore::from_rows(
        [
            (ALE, prototype(vec![slot(0, 0)])),
            (OWN_CATEGORY_ITEM, prototype(vec![slot(0, SLOT_CATEGORY)])),
            (
                TWO_SLOT_ITEM,
                prototype(vec![slot(0, 0), slot(1, SLOT_CATEGORY)]),
            ),
        ],
        [],
    ));
    let player = fixture.spawn_player(|player| {
        player.level = 60;
        player.items.push(stack(ALE, ALE, 23, 5));
        player
            .items
            .push(stack(OWN_CATEGORY_ITEM, OWN_CATEGORY_ITEM, 24, 5));
        player
            .items
            .push(stack(TWO_SLOT_ITEM, TWO_SLOT_ITEM, 25, 5));
    });
    let used = |counter| {
        Some(ItemCast {
            item: ObjectGuid::from_high_counter(shared::HighGuid::Item, counter),
            base_charges: -1,
        })
    };
    let drink = |fixture: &mut TestMap, item: Option<ItemCast>| {
        fixture.map().sim.cooldown_state.gcd_ready.clear();
        fixture.map().sim.cooldown_state.gcd_categories.clear();
        begin_cast(fixture.map(), player, ALE_SPELL, None, item, None, None)
    };

    assert!(drink(&mut fixture, used(ALE)), "the first ale goes down");
    assert!(
        !drink(&mut fixture, used(ALE)),
        "the second is held by category 59, which the first use recorded"
    );
    assert!(
        !drink(&mut fixture, used(TWO_SLOT_ITEM)),
        "the prototype's first slot naming the spell names no category, so 59 holds it whichever \
         slot the client used"
    );
    assert!(
        drink(&mut fixture, used(OWN_CATEGORY_ITEM)),
        "a prototype naming its own category reads that one, which nothing holds"
    );
}

/// A potion with nothing to do is refused and kept: a healing potion at full health answers
/// `ALREADY_AT_FULL_HEALTH`, a mana potion at full mana `ALREADY_AT_FULL_POWER`, and a potion that
/// both heals and restores mana is still drunk at full health while the mana is down. A healing
/// potion goes through once the health is down.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (the consumable arm,
/// :6467-6512)
#[tokio::test]
async fn a_consumable_with_nothing_to_restore_is_refused() {
    /// `SPELL_EFFECT_HEAL` / `SPELL_EFFECT_ENERGIZE`.
    const EFFECT_HEAL: i32 = 10;
    const EFFECT_ENERGIZE: i32 = 30;
    const HEALING_POTION: u32 = 441;
    const MANA_POTION: u32 = 437;
    const REJUVENATION_POTION: u32 = 2_370;
    let mut healing = spell(HEALING_POTION);
    healing.effect = [EFFECT_HEAL, 0, 0];
    healing.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    healing.base_points = [99, 0, 0];
    let mut mana_potion = spell(MANA_POTION);
    mana_potion.effect = [EFFECT_ENERGIZE, 0, 0];
    mana_potion.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    mana_potion.misc_value = [0, 0, 0]; // POWER_MANA
    mana_potion.base_points = [99, 0, 0];
    let mut rejuvenation = spell(REJUVENATION_POTION);
    rejuvenation.effect = [EFFECT_HEAL, EFFECT_ENERGIZE, 0];
    rejuvenation.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_CASTER, 0];
    rejuvenation.misc_value = [0, 0, 0];
    rejuvenation.base_points = [99, 99, 0];
    let mut fixture = TestMap::new().with_spells([healing, mana_potion, rejuvenation]);
    let mage = mage(&mut fixture, &[]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.max_health = 1000;
        player.health = 1000;
        for counter in [700, 701, 702] {
            // `test_dummy` is `ITEM_CLASS_CONSUMABLE` (0).
            player.items.push(stack(counter, counter, 23, 5));
        }
    }
    let drink = |fixture: &mut TestMap, spell_id: u32, counter: u32| {
        begin_cast(
            fixture.map(),
            mage,
            spell_id,
            None,
            Some(ItemCast {
                item: ObjectGuid::from_high_counter(shared::HighGuid::Item, counter),
                base_charges: -1,
            }),
            None,
            None,
        )
    };
    let _ = fixture.drain_packets(mage);

    assert!(!drink(&mut fixture, HEALING_POTION, 700));
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::ALREADY_AT_FULL_HEALTH.get())
    );
    assert!(!drink(&mut fixture, MANA_POTION, 701));
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::ALREADY_AT_FULL_POWER.get())
    );

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.power = 500;
    }
    assert!(
        drink(&mut fixture, REJUVENATION_POTION, 702),
        "the mana half still has work at full health"
    );

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.health = 400;
    }
    let _ = fixture.drain_packets(mage);
    assert!(
        drink(&mut fixture, HEALING_POTION, 700),
        "a wounded mage drinks the healing potion"
    );
}

/// A weapon of `subclass` worn in `slot` (15 main hand, 16 off hand, 17 ranged).
fn worn_weapon(guid_counter: u32, slot: u8, subclass: u8) -> OwnedItem {
    let mut weapon = OwnedItem::test_dummy(guid_counter);
    weapon.slot = slot;
    weapon.item_class = 2;
    weapon.item_subclass = subclass;
    weapon
}

/// `Spell::CheckItems`' equipped-item gate: a spell that needs an equipped weapon class looks for
/// one in EVERY weapon slot (main hand, off hand and ranged), so a dagger-only ability is
/// castable with a dagger in the off hand; with no fitting item at all it is refused
/// `SPELL_FAILED_EQUIPPED_ITEM_CLASS` (the gate's default), and a spell flagged
/// `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON` with an empty off hand is refused
/// `SPELL_FAILED_EQUIPPED_ITEM_CLASS_OFFHAND`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6536-6542) →
/// classic/src/game/Entities/Player.cpp `Player::HasItemFitToSpellReqirements` (:18643-18701)
#[tokio::test]
async fn an_equipped_weapon_requirement_scans_every_weapon_slot() {
    /// `ITEM_SUBCLASS_WEAPON_SWORD` / `_DAGGER`.
    const SWORD: u8 = 7;
    const DAGGER: u8 = 15;
    /// `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON`.
    const REQUIRES_OFFHAND_WEAPON: u32 = 0x0100_0000;
    const DAGGER_ONLY: u32 = 900_501;
    const OFFHAND_STRIKE: u32 = 900_502;
    let mut dagger_only = self_aura(DAGGER_ONLY, 0);
    dagger_only.equipped_item_class = 2;
    dagger_only.equipped_item_subclass_mask = 1 << DAGGER;
    let mut offhand_strike = self_aura(OFFHAND_STRIKE, 0);
    offhand_strike.equipped_item_class = 2;
    offhand_strike.attributes_ex3 = REQUIRES_OFFHAND_WEAPON;
    let mut fixture = TestMap::new().with_spells([dagger_only, offhand_strike]);
    let rogue = fixture.spawn_player(|player| {
        player.class = 4;
        player.level = 60;
        player
            .spells
            .extend_from_slice(&[DAGGER_ONLY, OFFHAND_STRIKE]);
    });
    let _ = fixture.drain_packets(rogue);

    assert!(!cast(&mut fixture, rogue, DAGGER_ONLY, None));
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::EQUIPPED_ITEM_CLASS.get()),
        "no weapon at all: the gate's default error"
    );
    assert!(!cast(&mut fixture, rogue, OFFHAND_STRIKE, None));
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::EQUIPPED_ITEM_CLASS_OFFHAND.get()),
        "an off-hand-weapon spell with an empty off hand"
    );

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(rogue) {
        player.items.push(worn_weapon(800, 15, SWORD));
        player.items.push(worn_weapon(801, 16, DAGGER));
    }
    assert!(
        cast(&mut fixture, rogue, DAGGER_ONLY, None),
        "a dagger in the off hand fits a dagger-only spell"
    );
}

/// A shield ability (Shield Wall: `EquippedItemClass` 4, subclass mask `0x40` = shield) is
/// refused `SPELL_FAILED_EQUIPPED_ITEM_CLASS` unless a shield sits in the off hand; an off-hand
/// sword does not count.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::HasItemFitToSpellReqirements`
/// (`case ITEM_CLASS_ARMOR`) called from classic/src/game/Spells/Spell.cpp `Spell::CheckItems`
#[tokio::test]
async fn a_shield_ability_needs_an_equipped_shield() {
    /// `ITEM_SUBCLASS_ARMOR_SHIELD`.
    const SHIELD: u8 = 6;
    const SHIELD_WALL: u32 = 871;
    let mut shield_wall = self_aura(SHIELD_WALL, 0);
    shield_wall.equipped_item_class = 4;
    shield_wall.equipped_item_subclass_mask = 1 << SHIELD;
    let mut fixture = TestMap::new().with_spells([shield_wall]);
    let warrior = fixture.spawn_player(|player| {
        player.class = 1;
        player.level = 60;
        player.spells.push(SHIELD_WALL);
        player.items.push(worn_weapon(810, 16, 7));
    });
    let _ = fixture.drain_packets(warrior);

    assert!(!cast(&mut fixture, warrior, SHIELD_WALL, None));
    assert_eq!(
        last_failure(&mut fixture, warrior),
        Some(Reason::EQUIPPED_ITEM_CLASS.get()),
        "an off-hand sword is no shield"
    );

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(warrior) {
        player.items.retain(|item| item.slot != 16);
        let mut shield = OwnedItem::test_dummy(811);
        shield.slot = 16;
        shield.item_class = 4;
        shield.item_subclass = SHIELD;
        player.items.push(shield);
    }
    assert!(
        cast(&mut fixture, warrior, SHIELD_WALL, None),
        "a shield in the off hand admits Shield Wall"
    );
}

/// A TRIGGERED cast still runs `Spell::CheckCast` (`SpellStart` → `PreCastCheck` →
/// `CheckCast(true)`), and `CheckItems`' equipped-item arm is not skipped for it: a player who
/// wears nothing that fits the spell's `EquippedItemClass` has the triggered cast refused, with
/// `SPELL_FAILED_DONT_REPORT` in place of the ordinary reason. Nothing lands.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6536-6542) — `return
/// m_IsTriggeredSpell ? SPELL_FAILED_DONT_REPORT : SpellCastResult(error);` — reached from
/// `Spell::SpellStart` (:3011) for every cast, triggered or not
#[tokio::test]
async fn a_triggered_cast_needing_an_unworn_item_is_refused_unreported() {
    /// `ITEM_SUBCLASS_WEAPON_DAGGER`.
    const DAGGER: u8 = 15;
    const DAGGER_PROC: u32 = 900_503;
    let mut dagger_proc = self_aura(DAGGER_PROC, 0);
    dagger_proc.equipped_item_class = 2;
    dagger_proc.equipped_item_subclass_mask = 1 << DAGGER;
    let mut fixture = TestMap::new().with_spells([dagger_proc]);
    let rogue = fixture.spawn_player(|player| {
        player.class = 4;
        player.level = 60;
    });
    let _ = fixture.drain_packets(rogue);

    cast_state::execute_cast(
        fixture.map(),
        rogue,
        DAGGER_PROC,
        rogue,
        0,
        None,
        None,
        true,
    );

    assert!(
        !fixture
            .map()
            .sim
            .aura
            .book
            .of(rogue)
            .iter()
            .any(|aura| aura.spell == DAGGER_PROC),
        "the triggered cast is refused before any effect lands"
    );
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::DONT_REPORT.get()),
        "a triggered refusal answers SPELL_FAILED_DONT_REPORT"
    );

    // With the dagger worn, the same triggered cast lands.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(rogue) {
        player.items.push(worn_weapon(820, 15, DAGGER));
    }
    cast_state::execute_cast(
        fixture.map(),
        rogue,
        DAGGER_PROC,
        rogue,
        0,
        None,
        None,
        true,
    );
    assert!(
        fixture
            .map()
            .sim
            .aura
            .book
            .of(rogue)
            .iter()
            .any(|aura| aura.spell == DAGGER_PROC),
        "a fitting item admits the triggered cast"
    );
}

/// A mana leech aimed at a unit whose power is not mana is a partially failed effect when the
/// spell has others: Withered Touch (11442: a periodic-damage aura and a mana leech) on a warrior
/// lands its damage aura with NO leech slot — the cast's `m_partialApplicationMask` strips that
/// effect from every target before it is handled.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5916-5928) and its
/// `partialApplication` lambda (:5174-5183), applied by `Spell::AddUnitTarget` (:900)
#[tokio::test]
async fn a_mana_leech_on_a_rage_user_lands_without_its_leech_slot() {
    /// `SPELL_AURA_PERIODIC_DAMAGE` / `SPELL_AURA_PERIODIC_MANA_LEECH`.
    const PERIODIC_DAMAGE: u32 = 3;
    const PERIODIC_MANA_LEECH: u32 = 64;
    const WITHERED_TOUCH: u32 = 11_442;
    let mut touch = spell(WITHERED_TOUCH);
    touch.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    touch.apply_aura = [PERIODIC_DAMAGE, PERIODIC_MANA_LEECH, 0];
    touch.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
    touch.amplitude = [3000, 3000, 0];
    touch.base_points = [9, 9, 0];
    touch.base_dice = [1, 1, 0];
    touch.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_spells([touch]);
    let warrior = fixture.spawn_player(|player| {
        player.class = 1;
        player.level = 60;
    });
    let ghoul = fixture.spawn_creature(|creature| creature.position.x = 2.0);

    cast_state::execute_cast(
        fixture.map(),
        ghoul,
        WITHERED_TOUCH,
        warrior,
        0,
        None,
        None,
        true,
    );

    let aura = fixture
        .map()
        .sim
        .aura
        .book
        .of(warrior)
        .iter()
        .find(|aura| aura.spell == WITHERED_TOUCH)
        .cloned()
        .expect("the damage half lands");
    assert!(
        aura.periodic.iter().any(|tick| tick.0 == PERIODIC_DAMAGE),
        "the periodic damage ticks"
    );
    assert!(
        !aura
            .periodic
            .iter()
            .any(|tick| tick.0 == PERIODIC_MANA_LEECH),
        "the leech slot was stripped, not applied dead"
    );
    assert_eq!(
        aura.effect_mask, 0b001,
        "the holder records the slot it has"
    );
}

/// A disarm needs a target wielding a main-hand weapon: Disarm (676, the disarm aura alone) at an
/// unarmed creature is refused `SPELL_FAILED_TARGET_NO_WEAPONS`, at an armed one it lands, and a
/// spell with another effect beside the disarm lands at an unarmed target without its disarm slot.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5943-5955, the
/// `SPELL_AURA_MOD_DISARM` arm) and its `partialApplication` lambda (:5174-5183);
/// classic/src/game/Entities/Creature.cpp `Creature::hasWeapon` (the virtual item's class)
#[tokio::test]
async fn a_disarm_needs_a_target_with_a_main_hand_weapon() {
    /// `SPELL_AURA_MOD_DISARM` / `SPELL_AURA_MOD_DECREASE_SPEED`.
    const MOD_DISARM: u32 = 67;
    const MOD_DECREASE_SPEED: u32 = 33;
    const DISARM: u32 = 676;
    const DISARM_AND_SLOW: u32 = 90_404;
    let mut disarm = spell(DISARM);
    disarm.effect = [EFFECT_APPLY_AURA, 0, 0];
    disarm.apply_aura = [MOD_DISARM, 0, 0];
    disarm.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    disarm.range_index = RANGE_30;
    disarm.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut both = disarm.clone();
    both.id = DISARM_AND_SLOW;
    both.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    both.apply_aura = [MOD_DISARM, MOD_DECREASE_SPEED, 0];
    both.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
    both.base_points = [0, -51, 0];
    both.base_dice = [0, 1, 0];
    let mut fixture = dbc_rows(TestMap::new().with_spells([disarm, both]));
    let caster = mage(&mut fixture, &[DISARM, DISARM_AND_SLOW]);
    let mob = |fixture: &mut TestMap, weapon_class: Option<u8>| {
        fixture.spawn_creature(|creature| {
            creature.position.x = 2.0;
            creature.max_health = 1000;
            creature.health = 1000;
            creature.equipment[0] = weapon_class.map(|class| crate::entities::VirtualItem {
                display: 1,
                info: [class, 0, 0, 0],
                sheath: 0,
            });
        })
    };
    let unarmed = mob(&mut fixture, None);
    // A shield-class virtual item in the main hand is not a weapon either.
    let shielded = mob(&mut fixture, Some(4));
    let armed = mob(&mut fixture, Some(2));
    let auras_of = |fixture: &mut TestMap, who: ObjectGuid| -> Vec<(u32, u8)> {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .map(|aura| (aura.spell, aura.effect_mask))
            .collect()
    };
    let _ = fixture.drain_packets(caster);

    for target in [unarmed, shielded] {
        assert!(!cast(&mut fixture, caster, DISARM, Some(target)));
        assert_eq!(
            last_failure(&mut fixture, caster),
            Some(Reason::TARGET_NO_WEAPONS.get())
        );
    }
    assert!(cast(&mut fixture, caster, DISARM, Some(armed)));
    assert_eq!(auras_of(&mut fixture, armed), [(DISARM, 0b001)]);

    assert!(cast(&mut fixture, caster, DISARM_AND_SLOW, Some(unarmed)));
    assert_eq!(
        auras_of(&mut fixture, unarmed),
        [(DISARM_AND_SLOW, 0b010)],
        "the slow lands, the disarm slot is dropped"
    );
}

/// A target immune to ONE aura slot of a multi-aura spell gets the holder without that slot: a
/// unit holding a state immunity to `SPELL_AURA_MOD_DECREASE_SPEED` takes a resistance-and-slow
/// curse as its resistance debuff alone, with no slow modifier riding along.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (the `notImmunedMask` loop)
/// → `Spell::DoAllEffectOnTarget` → `HandleEffects` per set bit, so `EffectApplyAura` never runs
/// for the immune slot
#[tokio::test]
async fn an_immune_aura_slot_is_left_off_the_holder() {
    /// `SPELL_AURA_MOD_RESISTANCE` / `SPELL_AURA_MOD_DECREASE_SPEED` / `SPELL_AURA_STATE_IMMUNITY`.
    const MOD_RESISTANCE: u32 = 22;
    const MOD_DECREASE_SPEED: u32 = 33;
    const STATE_IMMUNITY: u32 = 38;
    const CURSE: u32 = 90_402;
    const FREEDOM: u32 = 90_403;
    let mut curse = spell(CURSE);
    curse.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    curse.apply_aura = [MOD_RESISTANCE, MOD_DECREASE_SPEED, 0];
    curse.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
    curse.base_points = [-51, -51, 0];
    curse.base_dice = [1, 1, 0];
    curse.misc_value = [1, 0, 0];
    curse.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut freedom = spell(FREEDOM);
    freedom.effect = [EFFECT_APPLY_AURA, 0, 0];
    freedom.apply_aura = [STATE_IMMUNITY, 0, 0];
    freedom.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    freedom.misc_value = [MOD_DECREASE_SPEED.cast_signed(), 0, 0];
    let mut fixture = TestMap::new().with_spells([curse, freedom]);
    let warrior = fixture.spawn_player(|player| {
        player.class = 1;
        player.level = 60;
    });
    let ghoul = fixture.spawn_creature(|creature| creature.position.x = 2.0);
    cast_state::execute_cast(
        fixture.map(),
        warrior,
        FREEDOM,
        warrior,
        0,
        None,
        None,
        true,
    );

    cast_state::execute_cast(fixture.map(), ghoul, CURSE, warrior, 0, None, None, true);

    let aura = fixture
        .map()
        .sim
        .aura
        .book
        .of(warrior)
        .iter()
        .find(|aura| aura.spell == CURSE)
        .cloned()
        .expect("the non-immune slot lands");
    assert!(
        aura.modifiers
            .iter()
            .any(|&(kind, ..)| kind == MOD_RESISTANCE),
        "the resistance slot applies"
    );
    assert!(
        !aura
            .modifiers
            .iter()
            .any(|&(kind, ..)| kind == MOD_DECREASE_SPEED),
        "the immune slot builds no modifier"
    );
    assert_eq!(
        aura.effect_mask, 0b001,
        "the holder records the slot it has"
    );
}

/// The nuke [`ranged_nuke_fixture`] teaches.
const NUKE: u32 = 9_960;

/// A level-60 mage, a hostile creature 20 yards off and an instant, unavoidable fire nuke that
/// reaches it — school 2, so a creature behind a fire ward (`warded`) avoids it as `IMMUNE`.
fn ranged_nuke_fixture(warded: bool) -> (TestMap, ObjectGuid, ObjectGuid) {
    /// A self-cast `SPELL_AURA_SCHOOL_IMMUNITY` (39) fire ward.
    const FIRE_WARD: u32 = 9_961;
    const AURA_SCHOOL_IMMUNITY: u32 = 39;
    let mut fire = nuke(NUKE);
    fire.school = 2;
    fire.casting_time_index = CAST_INSTANT;
    fire.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut ward = self_aura(FIRE_WARD, 0);
    ward.apply_aura = [AURA_SCHOOL_IMMUNITY, 0, 0];
    ward.misc_value = [1 << 2, 0, 0];
    // Lesser Invisibility (3680, `aurainterruptflags = 80899`), for the caster to wear.
    let mut fixture = dbc_rows(TestMap::new()).with_spells([fire, ward, self_aura(3680, 80_899)]);
    let caster = mage(&mut fixture, &[NUKE]);
    let foe = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = 14;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.position.x = 20.0;
    });
    if warded {
        cast_state::execute_cast(fixture.map(), foe, FIRE_WARD, foe, 0, None, None, true);
        assert!(has_aura(&mut fixture, foe, FIRE_WARD), "the ward is up");
    }
    (fixture, caster, foe)
}

/// A player's hostile spell puts both sides in combat and turns the creature on him, but never
/// starts the player's own auto-attack: upstream's spell-hit engagement is combat and threat only,
/// and `Unit::Attack` for a player comes from his client's `CMSG_ATTACKSWING` alone.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CasterHitTargetWithSpell` (:6035-6041,
/// `AttackedBy` / `AddThreat` / `SetInCombatWithAggressor` / `SetInCombatWithVictim`, no `Attack`)
#[tokio::test]
async fn a_players_hostile_spell_hit_engages_without_starting_his_swing() {
    let (mut fixture, caster, foe) = ranged_nuke_fixture(false);

    cast_state::execute_cast(fixture.map(), caster, NUKE, foe, 0, None, None, false);

    assert!(
        fixture.map().sim.map.get(foe).map_or(0, Entity::health) < 5_000,
        "the nuke landed"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&foe)
            .map(|state| state.target),
        Some(caster),
        "the creature turns on the caster"
    );
    assert!(
        fixture.map().player_in_combat(caster),
        "the caster is in combat"
    );
    assert!(
        !fixture.map().sim.melee.state.contains_key(&caster),
        "the caster's own auto-attack never started"
    );
}

/// The same holds for a hostile spell the target avoided: the creature still engages, and the
/// caster still does not start swinging.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1229, the
/// `missInfo != SPELL_MISS_EVADE` arm) → classic/src/game/Entities/Unit.cpp
/// `Unit::CasterHitTargetWithSpell` (`success = false`)
#[tokio::test]
async fn a_players_avoided_hostile_spell_engages_without_starting_his_swing() {
    let (mut fixture, caster, foe) = ranged_nuke_fixture(true);

    cast_state::execute_cast(fixture.map(), caster, NUKE, foe, 0, None, None, false);

    assert_eq!(
        fixture.map().sim.map.get(foe).map_or(0, Entity::health),
        5_000,
        "the warded creature took nothing"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&foe)
            .map(|state| state.target),
        Some(caster),
        "the creature still turns on the caster"
    );
    assert!(
        !fixture.map().sim.melee.state.contains_key(&caster),
        "the caster's own auto-attack never started"
    );
}

/// Seeds the cast's script value in `OnCast` and records what `OnSuccessfulFinish` reads back.
struct OnCastSeedsTheFinish {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<u64>>>,
}

impl crate::scripts::SpellScript for OnCastSeedsTheFinish {
    fn on_cast(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.set_cast_value(7);
    }
    fn on_successful_finish(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        self.heard.lock().push(ctx.cast_value());
    }
}

/// A cast every target avoided has still gone off: `Spell::cast` runs `OnCast` and the
/// `AURA_INTERRUPT_FLAG_ACTION_LATE` purge after the GO and before `_handle_immediate_phase`,
/// whatever its targets rolled. So the script's `OnCast` seeds the value its finish reads (Goblin
/// Jumper Cables), and the caster's Lesser Invisibility ends, though the warded creature avoided
/// the nuke.
///
/// Live: Lesser Invisibility 3680 `aurainterruptflags = 80899` (has `0x10000`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3283-3291, `OnCast()` and
/// `RemoveAurasOnCast(AURA_INTERRUPT_FLAG_ACTION_LATE)` ahead of `_handle_immediate_phase`)
#[tokio::test]
async fn a_cast_every_target_avoided_still_runs_on_cast_and_the_late_aura_purge() {
    const LESSER_INVISIBILITY: u32 = 3680;
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let (fixture, caster, foe) = ranged_nuke_fixture(true);
    let mut fixture = fixture.with_spell_scripts([(
        NUKE,
        Box::new(OnCastSeedsTheFinish {
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>,
    )]);
    aura_state::add_aura(fixture.map(), caster, LESSER_INVISIBILITY);
    assert!(has_aura(&mut fixture, caster, LESSER_INVISIBILITY));

    cast_state::execute_cast(fixture.map(), caster, NUKE, foe, 0, None, None, false);

    assert_eq!(
        fixture.map().sim.map.get(foe).map_or(0, Entity::health),
        5_000,
        "the warded creature avoided the nuke"
    );
    assert_eq!(
        *heard.lock(),
        vec![7],
        "`OnCast` ran and seeded the value the finish reads"
    );
    assert!(
        !has_aura(&mut fixture, caster, LESSER_INVISIBILITY),
        "the cast went off, so ACTION_LATE ended Lesser Invisibility"
    );
}

/// Records, in order, the cast's `OnCast` and each avoider's `OnHit(missInfo)`, and whether the
/// caster still wore Lesser Invisibility as each avoider was processed.
struct RecordsCastAndMisses {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<(&'static str, bool)>>>,
}

impl crate::scripts::SpellScript for RecordsCastAndMisses {
    fn on_cast(&self, _ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        self.heard.lock().push(("cast", false));
    }
    fn on_miss(
        &self,
        ctx: &mut super::ScriptCtx<'_>,
        caster: ObjectGuid,
        _miss: spells::SpellMiss,
    ) {
        let invisible = ctx
            .task
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .any(|aura| aura.spell == 3680);
        self.heard.lock().push(("miss", invisible));
    }
}

/// An avoider of a cast that struck someone else is processed where every target is — in
/// `handle_immediate`'s `DoAllEffectOnTarget` walk, after `Spell::cast` has run `OnCast` and the
/// `AURA_INTERRUPT_FLAG_ACTION_LATE` purge. So the warded creature in a fire nova that burned its
/// neighbour is heard missing only after `OnCast`, and after the caster's Lesser Invisibility
/// ended.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3283-3291, `OnCast()` and
/// `RemoveAurasOnCast(AURA_INTERRUPT_FLAG_ACTION_LATE)`, then `_handle_immediate_phase` and
/// `handle_immediate`), `Spell::handle_immediate` (:3364-3365), `Spell::DoAllEffectOnTarget`
/// (:1322-1324)
#[tokio::test]
async fn a_partially_hit_casts_avoiders_are_processed_after_on_cast_and_the_late_purge() {
    const FIRE_NOVA: u32 = 9_423;
    /// A self-cast `SPELL_AURA_SCHOOL_IMMUNITY` (39) fire ward.
    const FIRE_WARD: u32 = 9_424;
    const AURA_SCHOOL_IMMUNITY: u32 = 39;
    const LESSER_INVISIBILITY: u32 = 3680;
    /// `TARGET_LOCATION_CASTER_SRC`.
    const TARGET_LOCATION_CASTER_SRC: u32 = 22;
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
    const ENEMY_AOE_AT_SRC: u32 = 15;
    /// `SpellRadius.dbc` row 18 (15 yards).
    const RADIUS_15: u32 = 18;
    let mut nova = spell(FIRE_NOVA);
    nova.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    nova.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    nova.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    nova.radius_index = [RADIUS_15, 0, 0];
    nova.base_points = [99, 0, 0];
    nova.base_dice = [1, 0, 0];
    nova.die_sides = [1, 0, 0];
    nova.school = 2;
    nova.casting_time_index = CAST_INSTANT;
    nova.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut ward = self_aura(FIRE_WARD, 0);
    ward.apply_aura = [AURA_SCHOOL_IMMUNITY, 0, 0];
    ward.misc_value = [1 << 2, 0, 0];
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture =
        dbc_rows(TestMap::new().with_spells([nova, ward, self_aura(LESSER_INVISIBILITY, 80_899)]))
            .with_dbc(|dbc| {
                dbc.push_spell_cast_time(CAST_INSTANT, 0);
                dbc.push_spell_radius(RADIUS_15, 15.0);
            })
            .with_spell_scripts([(
                FIRE_NOVA,
                Box::new(RecordsCastAndMisses {
                    heard: std::sync::Arc::clone(&heard),
                }) as Box<dyn crate::scripts::SpellScript>,
            )]);
    let caster = mage(&mut fixture, &[FIRE_NOVA]);
    let foe_at = |fixture: &mut TestMap, x: f32| {
        fixture.spawn_creature(|creature| {
            creature.level = 60;
            creature.faction = 14;
            creature.max_health = 5_000;
            creature.health = 5_000;
            creature.position.x = x;
        })
    };
    let burned = foe_at(&mut fixture, 4.0);
    let warded = foe_at(&mut fixture, 6.0);
    cast_state::execute_cast(
        fixture.map(),
        warded,
        FIRE_WARD,
        warded,
        0,
        None,
        None,
        true,
    );
    assert!(has_aura(&mut fixture, warded, FIRE_WARD), "the ward is up");
    aura_state::add_aura(fixture.map(), caster, LESSER_INVISIBILITY);

    cast_state::execute_cast(
        fixture.map(),
        caster,
        FIRE_NOVA,
        caster,
        0,
        None,
        None,
        false,
    );

    let health = |fixture: &mut TestMap, unit: ObjectGuid| {
        fixture.map().sim.map.get(unit).map_or(0, Entity::health)
    };
    assert!(health(&mut fixture, burned) < 5_000, "the nova burned one");
    assert_eq!(
        health(&mut fixture, warded),
        5_000,
        "the warded one avoided it"
    );
    assert_eq!(
        *heard.lock(),
        vec![("cast", false), ("miss", false)],
        "`OnCast` and the late purge ran before the avoider was processed"
    );
}

/// A channeled spell every target avoided still opens its channel, unless its own unit target's
/// entry is RESIST, REFLECT or IMMUNE2: an evading enemy leaves the Drain Life-shaped channel
/// running on it (and gets no quest credit for the landing, the channel being already open), while
/// a resisted channel never starts.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3489-3493, the
/// channel opens whatever the targets rolled), `Spell::WriteSpellGoTargets` (:4073-4077,
/// :4091-4095, `m_duration = 0` only for IMMUNE2 / RESIST / REFLECT on the unit target)
#[tokio::test]
async fn a_channel_every_target_evaded_still_opens() {
    const DRAIN: u32 = 9_420;
    /// A 5-second `SpellDuration.dbc` row.
    const FIVE_SECONDS: u32 = 7;
    let mut drain = nuke(DRAIN);
    drain.casting_time_index = CAST_INSTANT;
    drain.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    drain.duration_index = FIVE_SECONDS;
    let mut fixture = dbc_rows(TestMap::new().with_spells([drain])).with_dbc(|dbc| {
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(FIVE_SECONDS),
                duration: 5_000,
                duration_per_level: 0,
                max_duration: 5_000,
            });
    });
    let caster = mage(&mut fixture, &[DRAIN]);
    let foe = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = 14;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.position.x = 20.0;
    });
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(foe, Instant::now() + Duration::from_secs(10));

    cast_state::execute_cast(fixture.map(), caster, DRAIN, foe, 0, None, None, false);

    assert_eq!(
        fixture.map().sim.map.get(foe).map_or(0, Entity::health),
        5_000,
        "the evading creature took nothing"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .channels
            .get(&caster)
            .map(|channel| (channel.spell, channel.target)),
        Some((DRAIN, foe)),
        "the channel opens on its evading target"
    );
}

/// A Drain Life-shaped instant channel that reaches a creature 20 yards off, its script recording
/// what `OnSuccessfulFinish` reads back of the value `OnCast` seeded, and the caster. With
/// `evading`, the creature evades, so every target avoids the channel (which still opens).
fn channel_finish_fixture(
    evading: bool,
) -> (
    TestMap,
    ObjectGuid,
    ObjectGuid,
    std::sync::Arc<parking_lot::Mutex<Vec<u64>>>,
) {
    /// A 5-second `SpellDuration.dbc` row.
    const FIVE_SECONDS: u32 = 7;
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut drain = nuke(CHANNEL);
    drain.casting_time_index = CAST_INSTANT;
    drain.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    drain.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    drain.duration_index = FIVE_SECONDS;
    let mut fixture = dbc_rows(TestMap::new().with_spells([drain]))
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_INSTANT, 0);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                        FIVE_SECONDS,
                    ),
                    duration: 5_000,
                    duration_per_level: 0,
                    max_duration: 5_000,
                },
            );
        })
        .with_spell_scripts([(
            CHANNEL,
            Box::new(OnCastSeedsTheFinish {
                heard: std::sync::Arc::clone(&heard),
            }) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let caster = mage(&mut fixture, &[CHANNEL]);
    let foe = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = 14;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.position.x = 20.0;
    });
    if evading {
        fixture
            .map()
            .sim
            .melee
            .evade_timer
            .insert(foe, Instant::now() + Duration::from_secs(10));
    }
    (fixture, caster, foe, heard)
}

/// The channel [`channel_finish_fixture`] teaches.
const CHANNEL: u32 = 9_422;

/// A channel that opens has not finished: `_handle_immediate_phase` leaves it
/// `SPELL_STATE_CHANNELING`, so `handle_immediate` skips `finish(true)`, and the finish —
/// `OnSuccessfulFinish` with the value `OnCast` seeded, the combo drop, the triggered spells, the
/// auto-attack stop and the encounter credit — runs only when `Spell::update` sees the channel
/// run its course. That holds whether the channel struck its target or every target avoided it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3489-3493),
/// `Spell::handle_immediate` (:3375-3376), `Spell::update` (the `SPELL_STATE_CHANNELING` arm's
/// `m_timer == 0` → `finish()`)
#[tokio::test]
async fn a_channel_runs_its_successful_finish_when_it_ends_not_when_it_opens() {
    for evading in [false, true] {
        let (mut fixture, caster, foe, heard) = channel_finish_fixture(evading);

        cast_state::execute_cast(fixture.map(), caster, CHANNEL, foe, 0, None, None, false);

        assert_eq!(
            fixture.map().sim.map.get(foe).map_or(0, Entity::health) < 5_000,
            !evading,
            "the channel struck its target unless it evaded"
        );
        assert!(
            fixture.map().sim.cast.channels.contains_key(&caster),
            "the channel is open"
        );
        assert!(
            heard.lock().is_empty(),
            "an open channel has not finished (evading: {evading})"
        );

        fixture
            .map()
            .tick_spell_channels(Instant::now() + Duration::from_secs(6));

        assert!(!fixture.map().sim.cast.channels.contains_key(&caster));
        assert_eq!(
            *heard.lock(),
            vec![7],
            "the channel finished once, as it ran its course, with its cast value (evading: \
             {evading})"
        );
    }
}

/// A channel that is cancelled never finishes successfully: `Spell::cancel` runs `finish(false)`,
/// which returns before `OnSuccessfulFinish`, and the cast's value goes with it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (the `SPELL_STATE_CHANNELING` arm,
/// then `finish(false)`), `Spell::finish` (`if (!ok) return;`)
#[tokio::test]
async fn a_cancelled_channel_never_runs_its_successful_finish() {
    let (mut fixture, caster, foe, heard) = channel_finish_fixture(false);

    cast_state::execute_cast(fixture.map(), caster, CHANNEL, foe, 0, None, None, false);
    fixture.map().cancel_spell_channel(caster);
    fixture
        .map()
        .tick_spell_channels(Instant::now() + Duration::from_secs(6));

    assert!(
        heard.lock().is_empty(),
        "a cancelled channel does not finish"
    );
    assert!(
        !fixture
            .map()
            .sim
            .cast
            .script_values
            .contains_key(&(caster, CHANNEL)),
        "the cancelled cast's value is gone with it"
    );
}

/// A creature whose TEMPLATE is immune to the spell's school is a target like a warded one: the
/// cast lists it as `SPELL_MISS_IMMUNE` and still engages it, and it takes nothing.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2951-2954, the
/// `IsImmuneToSpell` arm → `SPELL_MISS_IMMUNE`) over classic/src/game/Entities/Creature.cpp
/// `Creature::IsImmuneToSpell` (:1993, `SchoolImmuneMask & (1 << spellInfo->School)`), then
/// classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1229) →
/// `Unit::CasterHitTargetWithSpell`
#[tokio::test]
async fn a_template_school_immune_creature_is_listed_immune_and_still_engages() {
    let (mut fixture, caster, foe) = ranged_nuke_fixture(false);
    fixture.map().sim.school_immunities =
        std::sync::Arc::new(std::collections::HashMap::from([(foe.entry(), 1_u32 << 2)]));
    let _ = fixture.drain_packets(caster);

    cast_state::execute_cast(fixture.map(), caster, NUKE, foe, 0, None, None, false);

    let gos: Vec<_> = fixture
        .drain_packets(caster)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                match wire::messages::parse_server(opcode.get(), &body) {
                    Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == NUKE => {
                        Some((go.hits, go.misses))
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        gos,
        vec![(
            Vec::new(),
            vec![(foe.raw(), spells::SpellMiss::IMMUNE.get())]
        )],
        "the creature is listed as an IMMUNE miss, not a hit"
    );
    assert_eq!(
        fixture.map().sim.map.get(foe).map_or(0, Entity::health),
        5_000,
        "the immune creature took nothing"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&foe)
            .map(|state| state.target),
        Some(caster),
        "the creature still turns on the caster"
    );
}

/// `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS`: a unit-targeted effect whose target list comes out of
/// `CheckTarget` empty fails the whole cast with `SPELL_FAILED_BAD_TARGETS` — no `SMSG_SPELL_GO`,
/// nothing landed — instead of going off at nobody. Here the spell's creature-type mask (undead)
/// strikes the humanoid it is aimed at off the list, the way Mind Control's explicit target can
/// drop out between the cast bar and its landing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-776) +
/// `Spell::FillTargetMap` (:628-629) + `Spell::cast` (:3260-3266)
#[tokio::test]
async fn a_require_all_targets_spell_with_an_empty_unit_list_fails_bad_targets() {
    const CONTROL: u32 = 9_970;
    const CREATURE_TYPE_HUMANOID: u8 = 7;
    /// `CreatureType` 6 (undead) as a `TargetCreatureType` mask bit.
    const UNDEAD_MASK: u32 = 1 << 5;
    let mut control = spell(CONTROL);
    control.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    control.apply_aura = [AURA_DUMMY, AURA_DUMMY, 0];
    control.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    control.target_creature_type = UNDEAD_MASK;
    control.attributes_ex = spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
    let mut fixture = dbc_rows(TestMap::new().with_spells([control]));
    let caster = mage(&mut fixture, &[CONTROL]);
    let humanoid = fixture.spawn_creature(|creature| {
        creature.creature_type = CREATURE_TYPE_HUMANOID;
        creature.faction = 21;
        creature.max_health = 1000;
        creature.health = 1000;
    });
    let _ = fixture.drain_packets(caster);

    cast_state::execute_cast(
        fixture.map(),
        caster,
        CONTROL,
        humanoid,
        0,
        None,
        None,
        true,
    );

    let packets = fixture.drain_packets(caster);
    let failure = packets.iter().rev().find_map(|packet| match packet {
        Outgoing::Packet { opcode, body }
            if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
        {
            body.get(REASON_OFFSET).copied()
        }
        _ => None,
    });
    assert_eq!(
        failure,
        Some(Reason::BAD_TARGETS.get()),
        "the empty unit list fails the cast"
    );
    assert!(
        !packets.iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_GO
        )),
        "a failed cast never goes off"
    );
    assert!(
        !has_aura(&mut fixture, caster, CONTROL),
        "and its caster-side half lands nothing either"
    );
}

/// The focus a hunter pet's ability costs is checked up front but TAKEN only once the cast's target
/// map is built: a cast `FillTargetMap` fails (`SPELL_FAILED_BAD_TARGETS`) returns from
/// `Spell::cast` before `TakePower`, and the pet keeps its focus. A cast that goes off pays it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3260-3276) — `FillTargetMap()`,
/// the `SPELL_STATE_FINISHED` return, then `TakePower()` (:4379)
#[tokio::test]
async fn a_pet_ability_failing_its_target_map_spends_no_focus() {
    const BITE: u32 = 9_971;
    const CREATURE_TYPE_HUMANOID: u8 = 7;
    /// `CreatureType` 6 (undead) as a `TargetCreatureType` mask bit.
    const UNDEAD_MASK: u32 = 1 << 5;
    const COST: u32 = 35;
    let mut bite = spell(BITE);
    bite.effect = [EFFECT_DUMMY, 0, 0];
    bite.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bite.target_creature_type = UNDEAD_MASK;
    bite.attributes_ex = spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
    bite.power_type = spells::POWER_FOCUS;
    bite.mana_cost = COST;
    let mut fixture = dbc_rows(TestMap::new().with_spells([bite]));
    let hunter = fixture.spawn_player(|player| player.class = 3);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);
    super::lifecycle_tests::tame(&mut fixture, hunter, pet, 60);
    let focus =
        |fixture: &mut TestMap| match fixture.map().sim.controlled.get(pet).map(|c| &c.aspect) {
            Some(crate::pets::Aspect::HunterPet(beast)) => beast.focus,
            _ => 0,
        };
    let full = focus(&mut fixture);
    let humanoid = fixture.spawn_creature(|creature| {
        creature.creature_type = CREATURE_TYPE_HUMANOID;
        creature.faction = 21;
        creature.position.x = 3.0;
    });

    cast_state::execute_cast(fixture.map(), pet, BITE, humanoid, 0, None, None, false);

    assert_eq!(
        focus(&mut fixture),
        full,
        "the failed target map returns before TakePower: no focus is spent"
    );

    // Control: at a target the creature-type mask admits, the cast goes off and pays.
    let undead = fixture.spawn_creature(|creature| {
        creature.creature_type = 6;
        creature.faction = 21;
        creature.position.x = 3.0;
    });
    cast_state::execute_cast(fixture.map(), pet, BITE, undead, 0, None, None, false);
    assert_eq!(
        focus(&mut fixture),
        full - COST,
        "a cast that goes off pays its focus"
    );
}

/// A hunter pet's commanded focus ability it cannot afford when it goes off is refused by
/// `Spell::cast`'s `CheckCast(false)` with `SPELL_FAILED_NO_POWER`, and — the cast being an
/// `m_petCast` spell — the owner is told through the pet opcode. The port refused it in silence.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3197-3206) → `Spell::CheckPower`
/// (:6373) → `Spell::SendCastResult` (:3813-3841, the `m_petCast` recipient)
#[tokio::test]
async fn a_commanded_pet_ability_short_of_focus_tells_the_owner() {
    const BITE: u32 = 9_972;
    const COST: u32 = 35;
    let mut bite = spell(BITE);
    bite.effect = [EFFECT_DUMMY, 0, 0];
    bite.range_index = RANGE_30;
    bite.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bite.power_type = spells::POWER_FOCUS;
    bite.mana_cost = COST;
    let mut fixture = dbc_rows(TestMap::new().with_spells([bite]));
    let hunter = fixture.spawn_player(|player| player.class = 3);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);
    super::lifecycle_tests::tame(&mut fixture, hunter, pet, 60);
    if let Some(crate::pets::Aspect::HunterPet(beast)) = fixture
        .map()
        .sim
        .controlled
        .get_mut(pet)
        .map(|c| &mut c.aspect)
    {
        beast.focus = COST - 1;
    }
    let victim = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.position.x = 3.0;
    });
    let _ = fixture.drain_packets(hunter);

    let _ = super::pet_ops::pet_spell_start(fixture.map(), pet, BITE, Some(victim), Instant::now());

    let refusals: Vec<Vec<u8>> = fixture
        .drain_packets(hunter)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_PET_CAST_FAILED => {
                Some(body)
            }
            _ => None,
        })
        .collect();
    let mut expected = BITE.to_le_bytes().to_vec();
    expected.extend_from_slice(&[2, Reason::NO_POWER.get()]);
    assert_eq!(
        refusals,
        vec![expected],
        "the owner is told the pet is short of focus"
    );
}

/// The hit list of every `SMSG_SPELL_GO` for `spell` that reached `observer`, in send order.
fn spell_go_hits(fixture: &mut TestMap, observer: ObjectGuid, spell: u32) -> Vec<Vec<u64>> {
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                match wire::messages::parse_server(opcode.get(), &body) {
                    Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == spell => {
                        Some(go.hits)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// The effect slots `spell`'s holder on `who` was built from (`0` when it holds none).
fn landed_slots(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> u8 {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .find(|aura| aura.spell == spell)
        .map_or(0, |aura| aura.effect_mask)
}

/// Dominion of Soul (16053, the Orb of Draconic Energy's enslavement) as `spell_template` holds
/// it: `MOD_POSSESS` on `TARGET_UNIT_SCRIPT_NEAR_CASTER` (Emberstrife, `spell_script_target`
/// 16053 → 10321), a `DUMMY` aura on the caster and `MOD_HASTE` on `TARGET_UNIT_ENEMY`, dragonkin
/// only and `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS`. The search radius is the 30-yard range row.
fn dominion_of_soul() -> (SpellTemplate, spells::ScriptTarget) {
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER`.
    const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
    /// `SPELL_AURA_MOD_POSSESS`.
    const AURA_MOD_POSSESS: u32 = 2;
    /// `SPELL_AURA_MOD_HASTE`.
    const AURA_MOD_HASTE: u32 = 138;
    /// `CreatureType` 2 (dragonkin) as a `TargetCreatureType` mask bit.
    const DRAGONKIN_MASK: u32 = 1 << 1;
    let mut dominion = spell(DOMINION_OF_SOUL);
    dominion.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, EFFECT_APPLY_AURA];
    dominion.apply_aura = [AURA_MOD_POSSESS, AURA_DUMMY, AURA_MOD_HASTE];
    dominion.implicit_target_a = [
        TARGET_UNIT_SCRIPT_NEAR_CASTER,
        TARGET_UNIT_CASTER,
        TARGET_UNIT_ENEMY,
    ];
    dominion.base_points = [61, 0, -26];
    dominion.target_creature_type = DRAGONKIN_MASK;
    dominion.attributes_ex = spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
    dominion.range_index = RANGE_30;
    dominion.max_level = 70;
    dominion.base_level = 57;
    dominion.spell_level = 57;
    dominion.spell_visual = 137;
    // Not in the row: the hit roll is skipped so the targeting is all the test sees.
    dominion.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    (
        dominion,
        spells::ScriptTarget {
            kind: 1,
            target_entry: NPC_EMBERSTRIFE,
            inverse_effect_mask: 0,
        },
    )
}

/// Dominion of Soul's id.
const DOMINION_OF_SOUL: u32 = 16_053;
/// Emberstrife, Dominion of Soul's `spell_script_target` creature.
const NPC_EMBERSTRIFE: u32 = 10_321;
/// `CREATURE_TYPE_DRAGONKIN`.
const CREATURE_TYPE_DRAGONKIN: u8 = 2;

/// A fixture holding Dominion of Soul and its script-target row, a level-60 mage, Emberstrife ten
/// yards off and a second hostile creature of `enemy_type` twelve yards off — the mage's explicit
/// target.
fn dominion_fixture(enemy_type: u8) -> (TestMap, ObjectGuid, ObjectGuid, ObjectGuid) {
    let (dominion, row) = dominion_of_soul();
    let mut fixture = dbc_rows(TestMap::new());
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([dominion])
            .with_script_targets([(DOMINION_OF_SOUL, row)]),
    );
    let caster = mage(&mut fixture, &[DOMINION_OF_SOUL]);
    let emberstrife = fixture.spawn_creature(|creature| {
        creature.entry = NPC_EMBERSTRIFE;
        creature.creature_type = CREATURE_TYPE_DRAGONKIN;
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 100;
        creature.position.x = 10.0;
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.creature_type = enemy_type;
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 12.0;
    });
    let _ = fixture.drain_packets(caster);
    (fixture, caster, emberstrife, enemy)
}

/// `Spell::FillTargetMap` builds one unit list per effect slot. Dominion of Soul's slot 0 lands on
/// the creature `TARGET_UNIT_SCRIPT_NEAR_CASTER` finds, slot 1 on the caster and slot 2 on the
/// cast's explicit enemy — never every target-side slot on the script creature. `SMSG_SPELL_GO`
/// lists `m_UniqueTargetInfo` in the order the slots filled it: Emberstrife, the caster, the
/// enemy.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:533-700) →
/// `Spell::SetTargetMap` (`TARGET_UNIT_SCRIPT_NEAR_CASTER` :2675, `TARGET_UNIT_CASTER` :2159,
/// `TARGET_UNIT_ENEMY` :2240) → `Spell::FillUnitTargets` → `Spell::AddUnitTarget` (:895-959)
#[tokio::test]
async fn dominion_of_soul_lands_each_effect_on_its_own_slots_targets() {
    let (mut fixture, caster, emberstrife, enemy) = dominion_fixture(CREATURE_TYPE_DRAGONKIN);

    cast_state::execute_cast(
        fixture.map(),
        caster,
        DOMINION_OF_SOUL,
        enemy,
        0,
        None,
        None,
        true,
    );

    assert_eq!(
        landed_slots(&mut fixture, emberstrife, DOMINION_OF_SOUL),
        0b001,
        "the script creature carries slot 0 alone"
    );
    assert_eq!(
        landed_slots(&mut fixture, caster, DOMINION_OF_SOUL),
        0b010,
        "the caster carries slot 1"
    );
    assert_eq!(
        landed_slots(&mut fixture, enemy, DOMINION_OF_SOUL),
        0b100,
        "the explicit enemy carries slot 2"
    );
    assert_eq!(
        spell_go_hits(&mut fixture, caster, DOMINION_OF_SOUL),
        vec![vec![emberstrife.raw(), caster.raw(), enemy.raw()]],
        "the GO lists every unique target in slot order"
    );
}

/// `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` is judged per effect slot: Dominion of Soul's script slot
/// finds Emberstrife, but its `TARGET_UNIT_ENEMY` slot's list is empty once the dragonkin-only
/// creature-type mask strikes the humanoid it is aimed at, and that one empty list fails the cast
/// with `SPELL_FAILED_BAD_TARGETS`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:744-776, per
/// `tmpUnitList[effect][A/B]`)
#[tokio::test]
async fn a_require_all_targets_spell_fails_when_one_slots_list_is_empty() {
    const CREATURE_TYPE_HUMANOID: u8 = 7;
    let (mut fixture, caster, emberstrife, enemy) = dominion_fixture(CREATURE_TYPE_HUMANOID);

    cast_state::execute_cast(
        fixture.map(),
        caster,
        DOMINION_OF_SOUL,
        enemy,
        0,
        None,
        None,
        true,
    );

    let packets = fixture.drain_packets(caster);
    let failure = packets.iter().rev().find_map(|packet| match packet {
        Outgoing::Packet { opcode, body }
            if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
        {
            body.get(REASON_OFFSET).copied()
        }
        _ => None,
    });
    assert_eq!(
        failure,
        Some(Reason::BAD_TARGETS.get()),
        "the enemy slot's empty list fails the cast"
    );
    assert!(
        !packets.iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_GO
        )),
        "a failed cast never goes off"
    );
    assert_eq!(
        landed_slots(&mut fixture, emberstrife, DOMINION_OF_SOUL),
        0,
        "and Emberstrife is not enslaved"
    );
}

/// Slice and Dice (5171): a `DUMMY` on `TARGET_UNIT_ENEMY` and the haste aura on
/// `TARGET_UNIT_CASTER`. The caster is a `m_UniqueTargetInfo` entry of its own even though no
/// target-side list gathered it, so `SMSG_SPELL_GO` lists it as a hit after the enemy.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` → `Spell::AddUnitTarget`
/// (:959) + `Spell::WriteSpellGoTargets` (:4068-4099)
#[tokio::test]
async fn a_caster_side_effect_puts_the_caster_in_the_spell_go_hit_list() {
    const SLICE_AND_DICE: u32 = 5_171;
    /// `SPELL_AURA_MOD_HASTE`.
    const AURA_MOD_HASTE: u32 = 138;
    let mut slice = spell(SLICE_AND_DICE);
    slice.effect = [EFFECT_DUMMY, EFFECT_APPLY_AURA, 0];
    slice.apply_aura = [0, AURA_MOD_HASTE, 0];
    slice.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    slice.base_points = [0, 19, 0];
    slice.range_index = RANGE_30;
    slice.spell_visual = 254;
    slice.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = dbc_rows(TestMap::new().with_spells([slice]));
    let rogue = mage(&mut fixture, &[SLICE_AND_DICE]);
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 3.0;
    });
    let _ = fixture.drain_packets(rogue);

    cast_state::execute_cast(
        fixture.map(),
        rogue,
        SLICE_AND_DICE,
        enemy,
        0,
        None,
        None,
        true,
    );

    assert_eq!(
        spell_go_hits(&mut fixture, rogue, SLICE_AND_DICE),
        vec![vec![enemy.raw(), rogue.raw()]],
        "the enemy and then the caster are both listed as hit"
    );
    assert!(
        has_aura(&mut fixture, rogue, SLICE_AND_DICE),
        "and the haste lands on the caster"
    );
}

/// `SPELL_ATTR_EX_FINISHING_MOVE_DAMAGE`: the spell spends combo points.
const FINISHING_MOVE: u32 = 0x0010_0000;

/// A Slice and Dice-shaped finisher made hostile: school damage on `TARGET_UNIT_ENEMY`, a haste
/// aura on `TARGET_UNIT_CASTER`.
fn hostile_finisher(id: u32) -> SpellTemplate {
    /// `SPELL_AURA_MOD_HASTE`.
    const AURA_MOD_HASTE: u32 = 138;
    let mut finisher = spell(id);
    finisher.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_APPLY_AURA, 0];
    finisher.apply_aura = [0, AURA_MOD_HASTE, 0];
    finisher.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    finisher.base_points = [9, 19, 0];
    finisher.base_dice = [1, 0, 0];
    finisher.die_sides = [1, 0, 0];
    finisher.school = 1;
    finisher.range_index = RANGE_30;
    finisher.spell_visual = 254;
    finisher.attributes_ex |= FINISHING_MOVE;
    finisher
}

/// One `SMSG_SPELL_GO`'s hit guids and `(guid, SpellMissInfo)` miss entries.
type GoTargets = (Vec<u64>, Vec<(u64, u8)>);

/// The `(hits, misses)` of every `SMSG_SPELL_GO` for `spell` that `observer` was sent.
fn spell_go_targets(fixture: &mut TestMap, observer: ObjectGuid, spell: u32) -> Vec<GoTargets> {
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                match wire::messages::parse_server(opcode.get(), &body) {
                    Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == spell => {
                        Some((go.hits, go.misses))
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// A hostile finisher whose enemy entry is avoided keeps the rogue's combo points even though its
/// caster entry is struck and its self-haste lands: "Not drop combopoints if negative spell and if
/// any miss on enemy exist".
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786)
#[tokio::test]
async fn a_hostile_finisher_avoided_by_its_enemy_keeps_the_combo_points() {
    const FINISHER: u32 = 90_101;
    let mut fixture = dbc_rows(TestMap::new().with_spells([hostile_finisher(FINISHER)]));
    let rogue = mage(&mut fixture, &[FINISHER]);
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 3.0;
    });
    fixture.map().sim.combo.insert(rogue, (enemy, 3));
    // An evading enemy answers `SPELL_MISS_EVADE` before any roll.
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(enemy, Instant::now() + Duration::from_secs(10));
    let _ = fixture.drain_packets(rogue);

    cast_state::execute_cast(fixture.map(), rogue, FINISHER, enemy, 0, None, None, true);

    assert_eq!(
        spell_go_targets(&mut fixture, rogue, FINISHER),
        vec![(
            vec![rogue.raw()],
            vec![(enemy.raw(), spells::SpellMiss::EVADE.get())]
        )],
        "the enemy evades and the caster entry is struck"
    );
    assert!(
        has_aura(&mut fixture, rogue, FINISHER),
        "the self-haste lands on the rogue"
    );
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        Some((enemy, 3)),
        "and the points survive the enemy's evade"
    );
}

/// What a caster had banked: the unit its points sit on and how many.
type BankedCombo = Option<(ObjectGuid, u8)>;

/// Records the caster's banked combo points as its cast's `OnSuccessfulFinish` runs.
struct FinishSeesTheComboPoints {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<BankedCombo>>>,
}

impl crate::scripts::SpellScript for FinishSeesTheComboPoints {
    fn on_successful_finish(&self, ctx: &mut super::ScriptCtx<'_>, caster: ObjectGuid) {
        let banked = ctx.task.sim.combo.get(&caster).copied();
        self.heard.lock().push(banked);
    }
}

/// An instant finisher spends its points in `Spell::finish`, after `OnSuccessfulFinish`: the
/// finish hook still sees them banked, and only then does `ClearComboPoints` drop them. The drop
/// is gated on the caster being a player and the spell needing combo points, never on what its
/// landing did: a spell whose damage merely scales per point (`EffectPointsPerComboPoint`) but
/// carries neither finisher attribute leaves the points banked.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3766-3786, `OnSuccessfulFinish()`
/// then `if (m_trueCaster->IsPlayer() && NeedsComboPoints(m_spellInfo)) ... ClearComboPoints()`)
#[tokio::test]
async fn an_instant_finisher_drops_its_points_after_its_successful_finish() {
    const FINISHER: u32 = 90_103;
    const SCALING: u32 = 90_104;
    let mut scaling = hostile_finisher(SCALING);
    scaling.attributes_ex &= !FINISHING_MOVE;
    scaling.points_per_combo = [5.0, 0.0, 0.0];
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorder = || {
        Box::new(FinishSeesTheComboPoints {
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = dbc_rows(TestMap::new().with_spells([hostile_finisher(FINISHER), scaling]))
        .with_spell_scripts([(FINISHER, recorder()), (SCALING, recorder())]);
    let rogue = mage(&mut fixture, &[FINISHER, SCALING]);
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 100_000;
        creature.health = 100_000;
        creature.position.x = 3.0;
    });
    fixture.map().sim.cast.ignore_hit_calculation = true;

    fixture.map().sim.combo.insert(rogue, (enemy, 3));
    cast_state::execute_cast(fixture.map(), rogue, SCALING, enemy, 0, None, None, true);
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        Some((enemy, 3)),
        "a per-point spell without the finisher attributes leaves the points banked"
    );

    cast_state::execute_cast(fixture.map(), rogue, FINISHER, enemy, 0, None, None, true);
    assert_eq!(
        *heard.lock(),
        vec![Some((enemy, 3)), Some((enemy, 3))],
        "each `OnSuccessfulFinish` runs with the points still banked"
    );
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        None,
        "and the finisher drops them after it"
    );
}

/// A creature's own-targeted hostile effect is rolled like any other `m_UniqueTargetInfo` entry:
/// a caster in evade mode answers `SPELL_MISS_EVADE` to its own self-damage, is listed as that
/// miss, and takes nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:946, `SpellHitResult` for
/// every new entry, the caster's included) → classic/src/game/Entities/Unit.cpp
/// `Unit::SpellHitResult` (:2907-2908)
#[tokio::test]
async fn an_evading_caster_evades_its_own_hostile_self_targeted_effect() {
    const SELF_DAMAGE: u32 = 90_102;
    let mut burn = spell(SELF_DAMAGE);
    burn.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    burn.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    burn.base_points = [99, 0, 0];
    burn.base_dice = [1, 0, 0];
    burn.die_sides = [1, 0, 0];
    burn.school = 1;
    burn.spell_visual = 254;
    let mut fixture = dbc_rows(TestMap::new().with_spells([burn]));
    let observer = mage(&mut fixture, &[]);
    let creature = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 3.0;
    });
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(creature, Instant::now() + Duration::from_secs(10));
    let _ = fixture.drain_packets(observer);

    cast_state::execute_cast(
        fixture.map(),
        creature,
        SELF_DAMAGE,
        creature,
        0,
        None,
        None,
        true,
    );

    assert_eq!(
        spell_go_targets(&mut fixture, observer, SELF_DAMAGE),
        vec![(
            Vec::new(),
            vec![(creature.raw(), spells::SpellMiss::EVADE.get())]
        )],
        "the caster's own entry is listed as an evade"
    );
    assert_eq!(
        fixture.map().sim.map.get(creature).map(Entity::health),
        Some(1000),
        "and the self-damage never lands"
    );
}

/// Empty Phial (11513) creates the Full Leaden Collection Phial through one effect slot naming the
/// caster in A and `TARGET_UNIT_SCRIPT_NEAR_CASTER` in B. Upstream fills the two sides as two
/// lists, so the item effect lands on the caster as well as on the irradiated creature, and the
/// player gets the phial.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:589-592) →
/// `Spell::FillUnitTargets` (:748-779, `tmpUnitList[A]` and `[B]` added separately)
#[tokio::test]
async fn an_effect_naming_the_caster_in_a_and_a_unit_in_b_lands_on_both() {
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER`.
    const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
    const EMPTY_PHIAL: u32 = 11_513;
    const FULL_LEADEN_COLLECTION_PHIAL: u32 = 9_284;
    const NPC_IRRADIATED_INVADER: u32 = 6_213;
    let mut phial = spell(EMPTY_PHIAL);
    phial.effect = [EFFECT_CREATE_ITEM, 0, 0];
    phial.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    phial.implicit_target_b = [TARGET_UNIT_SCRIPT_NEAR_CASTER, 0, 0];
    phial.item_type = [FULL_LEADEN_COLLECTION_PHIAL, 0, 0];
    phial.base_dice = [1, 0, 0];
    phial.range_index = RANGE_30;
    let row = spells::ScriptTarget {
        kind: 1,
        target_entry: NPC_IRRADIATED_INVADER,
        inverse_effect_mask: 0,
    };
    let mut fixture = dbc_rows(TestMap::new());
    fixture.map().sim.loot_state = super::loot_state::LootState::new(std::sync::Arc::new(
        crate::loot::LootStore::with_modeled_items([(FULL_LEADEN_COLLECTION_PHIAL, 1, 0)])
            // Modelled as a plain consumable: the live quest item would also need its quest.
            .with_item_class(FULL_LEADEN_COLLECTION_PHIAL, 0, 5),
    ));
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([phial]).with_script_targets([(EMPTY_PHIAL, row)]),
    );
    let player = mage(&mut fixture, &[EMPTY_PHIAL]);
    let invader = fixture.spawn_creature(|creature| {
        creature.entry = NPC_IRRADIATED_INVADER;
        creature.faction = 21;
        creature.level = 30;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 5.0;
    });

    cast_state::execute_cast(
        fixture.map(),
        player,
        EMPTY_PHIAL,
        invader,
        0,
        None,
        None,
        true,
    );

    assert_eq!(
        held(&mut fixture, player, FULL_LEADEN_COLLECTION_PHIAL).0,
        1,
        "the caster side creates the phial in the player's bags"
    );
}

/// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
const FRIEND_AOE_AT_SRC: u32 = 30;
/// `SpellRadius.dbc` row 18 (15 yards).
const RADIUS_15: u32 = 18;
/// The players' shared faction template.
const PLAYER_TEMPLATE: u32 = 1;

/// One effect slot naming the explicit enemy in A and the friends around the caster in B, with an
/// inert aura to show where it landed; a level-60 human mage casting it, a fellow human four yards
/// off and a hostile creature of `enemy_type` five yards off (the explicit target). Returns the
/// fixture, the mage, the friend and the enemy.
fn two_sided_fixture(
    id: u32,
    attributes_ex: u32,
    creature_type_mask: u32,
    enemy_type: u8,
) -> (TestMap, ObjectGuid, ObjectGuid, ObjectGuid) {
    let mut both = spell(id);
    both.effect = [EFFECT_APPLY_AURA, 0, 0];
    both.apply_aura = [AURA_DUMMY, 0, 0];
    both.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    both.implicit_target_b = [FRIEND_AOE_AT_SRC, 0, 0];
    both.radius_index = [RADIUS_15, 0, 0];
    both.range_index = RANGE_30;
    both.spell_visual = 254;
    both.attributes_ex = attributes_ex;
    both.target_creature_type = creature_type_mask;
    both.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_spells([both]).with_dbc(|dbc| {
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        dbc.push_spell_radius(RADIUS_15, 15.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
    });
    let caster = fixture.spawn_player(|player| {
        player.race = 1;
        player.class = CLASS_MAGE;
        player.level = 60;
        player.spells.push(id);
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 4.0;
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.creature_type = enemy_type;
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 5.0;
    });
    let _ = fixture.drain_packets(caster);
    (fixture, caster, friend, enemy)
}

/// The A and B sides of one effect slot are two lists, not one: a slot naming the explicit enemy
/// in A and sweeping the caster's friends in B lands its effect on the enemy and on the friend
/// alike.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:589-592, `SetTargetMap`
/// per side into `tmpUnitList[A/B]`) → `Spell::FillUnitTargets` (:748-779)
#[tokio::test]
async fn a_slot_lands_on_the_units_of_both_its_sides() {
    const SPELL_ID: u32 = 90_103;
    let (mut fixture, caster, friend, enemy) = two_sided_fixture(SPELL_ID, 0, 0, 7);

    cast_state::execute_cast(fixture.map(), caster, SPELL_ID, enemy, 0, None, None, true);

    assert!(
        has_aura(&mut fixture, enemy, SPELL_ID),
        "side A lands on the explicit enemy"
    );
    assert!(
        has_aura(&mut fixture, friend, SPELL_ID),
        "and side B on the friend it swept"
    );
}

/// A `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` spell is judged per side, not per slot: when the
/// creature-type filter (humanoids only) strikes the beast enemy off side A, the cast fails with
/// `SPELL_FAILED_BAD_TARGETS` even though side B's friendly sweep kept its humanoid friend.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:748-779, the
/// all-or-nothing gate inside the per-side loop)
#[tokio::test]
async fn a_require_all_targets_spell_fails_when_one_side_of_a_slot_is_empty() {
    const SPELL_ID: u32 = 90_105;
    /// `CreatureType` 7 (humanoid, every player) as a `TargetCreatureType` mask bit.
    const HUMANOID_MASK: u32 = 1 << 6;
    /// `CREATURE_TYPE_BEAST`.
    const CREATURE_TYPE_BEAST: u8 = 1;
    let (mut fixture, caster, friend, enemy) = two_sided_fixture(
        SPELL_ID,
        spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS,
        HUMANOID_MASK,
        CREATURE_TYPE_BEAST,
    );

    cast_state::execute_cast(fixture.map(), caster, SPELL_ID, enemy, 0, None, None, false);

    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "the emptied enemy side fails the cast"
    );
    assert!(
        !has_aura(&mut fixture, friend, SPELL_ID),
        "and the friend side lands nothing"
    );
}

/// Two area auras naming the same friendly sweep: `SpellTargetMgr` drops the second effect's B
/// side without folding it (an area-aura source never folds a later area unit target), so that
/// effect lands on no swept unit. Here the second effect is a plain unit effect sharing the sweep:
/// the friend in range takes the area aura's sweep from effect 0 only, and effect 1's heal reaches
/// nobody.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:369-370,
/// the `TARGET_TYPE_SPECIAL_UNIT` exception) → classic/src/game/Spells/Spell.cpp
/// `Spell::FillUnitTargets` (`ignoredTargets`, :752-753)
#[tokio::test]
async fn a_side_an_area_aura_dropped_gathers_nothing() {
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`.
    const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
    /// `SPELL_EFFECT_HEAL`.
    const EFFECT_HEAL: i32 = 10;
    /// `TARGET_LOCATION_CASTER_SRC`.
    const TARGET_LOCATION_CASTER_SRC: u32 = 22;
    const SPELL_ID: u32 = 90_104;
    let mut dropped = spell(SPELL_ID);
    dropped.effect = [EFFECT_APPLY_AREA_AURA_PARTY, EFFECT_HEAL, 0];
    dropped.apply_aura = [AURA_DUMMY, 0, 0];
    dropped.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    dropped.implicit_target_b = [FRIEND_AOE_AT_SRC, FRIEND_AOE_AT_SRC, 0];
    dropped.radius_index = [RADIUS_15, RADIUS_15, 0];
    dropped.base_points = [0, 99, 0];
    dropped.base_dice = [0, 1, 0];
    dropped.die_sides = [0, 1, 0];
    dropped.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_spells([dropped]).with_dbc(|dbc| {
        dbc.push_spell_radius(RADIUS_15, 15.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
    });
    let priest = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.max_health = 1000;
        player.health = 500;
        player.position.x = 4.0;
    });

    cast_state::execute_cast(fixture.map(), priest, SPELL_ID, priest, 0, None, None, true);

    assert_eq!(
        fixture.map().sim.map.get(friend).map(Entity::health),
        Some(500),
        "the dropped side heals nobody"
    );
}

/// Holy Nova's creature version (23858, here in a player's hands) sweeps two different sets in one
/// cast: slot 0's
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` damages the enemies around the caster and slot 1's
/// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC` heals its friends. Each effect lands on its own
/// slot's sweep only — the damage never reaches an ally, the heal never an enemy.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` → `Spell::SetTargetMap`
/// (:2379-2422, run per effect index) → `Spell::FillUnitTargets`
#[tokio::test]
async fn holy_novas_creature_version_damages_its_enemies_and_heals_its_friends() {
    const HOLY_NOVA: u32 = 23_858;
    /// `SPELL_EFFECT_HEAL`.
    const EFFECT_HEAL: i32 = 10;
    /// `TARGET_LOCATION_CASTER_SRC`.
    const TARGET_LOCATION_CASTER_SRC: u32 = 22;
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
    const ENEMY_AOE_AT_SRC: u32 = 15;
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
    const FRIEND_AOE_AT_SRC: u32 = 30;
    /// `SpellRadius.dbc` row 18 (15 yards).
    const RADIUS_15: u32 = 18;
    /// The players' shared faction template.
    const PLAYER_TEMPLATE: u32 = 1;
    let mut nova = spell(HOLY_NOVA);
    nova.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_HEAL, 0];
    nova.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, TARGET_LOCATION_CASTER_SRC, 0];
    nova.implicit_target_b = [ENEMY_AOE_AT_SRC, FRIEND_AOE_AT_SRC, 0];
    nova.radius_index = [RADIUS_15, RADIUS_15, 0];
    nova.base_points = [99, 99, 0];
    nova.base_dice = [1, 1, 0];
    nova.die_sides = [1, 1, 0];
    nova.school = 1;
    nova.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_spells([nova]).with_dbc(|dbc| {
        dbc.push_spell_radius(RADIUS_15, 15.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
    });
    let priest = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.max_health = 1000;
        player.health = 500;
        player.position.x = 4.0;
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 6.0;
    });

    cast_state::execute_cast(
        fixture.map(),
        priest,
        HOLY_NOVA,
        priest,
        0,
        None,
        None,
        true,
    );

    let health = |fixture: &mut TestMap, unit: ObjectGuid| {
        fixture.map().sim.map.get(unit).map_or(0, Entity::health)
    };
    assert!(
        health(&mut fixture, enemy) < 1000,
        "the enemy sweep takes the damage"
    );
    assert!(
        health(&mut fixture, friend) > 500,
        "the friendly sweep takes the heal"
    );
}

/// A TRIGGERED focus ability neither checks nor takes the pet's focus. `CheckCast` runs
/// `CheckPower` only for a cast that is neither triggered nor cost-exempt, so a triggered cast's
/// `m_powerCost` is never priced, and `TakePower` returns before touching the pool for a cast an
/// aura triggered (or an item cast). A pet with no focus left still gets the triggered cast off.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`'s
/// `if (!m_ignoreCosts && !m_IsTriggeredSpell) CheckPower(strict)` (:5151-5153),
/// `Spell::TakePower`'s `if (m_CastItem || m_triggeredByAuraSpell || !m_caster) return;` (:4381)
#[tokio::test]
async fn a_triggered_pet_ability_neither_checks_nor_takes_focus() {
    const BITE: u32 = 9_972;
    const COST: u32 = 35;
    let mut bite = spell(BITE);
    bite.effect = [EFFECT_APPLY_AURA, 0, 0];
    bite.apply_aura = [AURA_DUMMY, 0, 0];
    bite.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bite.power_type = spells::POWER_FOCUS;
    bite.mana_cost = COST;
    let mut fixture = dbc_rows(TestMap::new().with_spells([bite]));
    let hunter = fixture.spawn_player(|player| player.class = 3);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);
    super::lifecycle_tests::tame(&mut fixture, hunter, pet, 60);
    let focus =
        |fixture: &mut TestMap| match fixture.map().sim.controlled.get(pet).map(|c| &c.aspect) {
            Some(crate::pets::Aspect::HunterPet(beast)) => beast.focus,
            _ => 0,
        };
    let full = focus(&mut fixture);
    assert!(full >= COST, "the tamed pet starts with focus to spend");
    let victim = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.position.x = 3.0;
    });

    cast_state::execute_cast(fixture.map(), pet, BITE, victim, 0, None, None, true);

    assert!(
        has_aura(&mut fixture, victim, BITE),
        "the triggered ability goes off"
    );
    assert_eq!(
        focus(&mut fixture),
        full,
        "and TakePower takes no focus for it"
    );

    // A pet with no focus left at all is not refused a triggered cast: `CheckPower` never runs.
    if let Some(crate::pets::Aspect::HunterPet(beast)) = fixture
        .map()
        .sim
        .controlled
        .get_mut(pet)
        .map(|c| &mut c.aspect)
    {
        beast.focus = 0;
    }
    aura_state::remove_aura(fixture.map(), victim, BITE);
    cast_state::execute_cast(fixture.map(), pet, BITE, victim, 0, None, None, true);
    assert!(
        has_aura(&mut fixture, victim, BITE),
        "a focus-starved pet still gets a triggered ability off"
    );
    assert_eq!(focus(&mut fixture), 0, "and its pool is left as it was");
}

/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
const ENEMY_AOE_AT_SRC: u32 = 15;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
const ENEMY_AOE_AT_DEST: u32 = 16;
/// `TARGET_LOCATION_DATABASE`.
const TARGET_LOCATION_DATABASE: u32 = 17;
/// `TARGET_LOCATION_CASTER_DEST`.
const TARGET_LOCATION_CASTER_DEST: u32 = 18;
/// `TARGET_LOCATION_CASTER_SRC`.
const TARGET_LOCATION_CASTER_SRC: u32 = 22;
/// `SPELL_EFFECT_ENERGIZE`.
const EFFECT_ENERGIZE: i32 = 30;
/// `SPELL_EFFECT_SUMMON_WILD`.
const EFFECT_SUMMON_WILD: i32 = 41;
/// `SPELL_EFFECT_TRIGGER_SPELL`.
const EFFECT_TRIGGER_SPELL: i32 = 64;

/// Two level-60 hostile creatures standing at `xs` along the x axis, for an area sweep to find.
fn two_enemies(fixture: &mut TestMap, xs: [f32; 2]) -> [ObjectGuid; 2] {
    xs.map(|x| {
        fixture.spawn_creature(|creature| {
            creature.faction = 21;
            creature.level = 60;
            creature.max_health = 100_000;
            creature.health = 100_000;
            creature.position.x = x;
        })
    })
}

/// Breath (17086, Eranikus the Chained's) as `spell_template` holds it: fire school damage swept
/// from its `spell_target_position` spot (`TARGET_LOCATION_DATABASE` →
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`, 30 yards), and a `TRIGGER_SPELL` of the next Breath
/// (17087) naming no target mode at all. That slot's implicit type is `TARGET_TYPE_NONE`: it runs
/// once per cast with no unit target, however many enemies the blast strikes. The triggered Breath
/// here is a stand-in self aura, so its `SMSG_SPELL_GO`s count its casts.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:600-602,
/// `m_targetlessMask`) → `Spell::_handle_immediate_phase` (:3460) →
/// `Spell::DoAllTargetlessEffects` (:1521-1527)
#[tokio::test]
async fn breaths_trigger_runs_once_however_many_enemies_the_blast_strikes() {
    const BREATH: u32 = 17_086;
    const NEXT_BREATH: u32 = 17_087;
    /// `SpellRadius.dbc` row 10 (30 yards).
    const RADIUS_30: u32 = 10;
    /// `SpellRange.dbc` row 13 (anywhere).
    const RANGE_ANYWHERE: u32 = 13;
    let mut breath = spell(BREATH);
    breath.school = 2;
    breath.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    breath.attributes_ex = 136;
    breath.range_index = RANGE_ANYWHERE;
    breath.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_TRIGGER_SPELL, 0];
    breath.base_points = [1274, 0, 0];
    breath.die_sides = [451, 0, 0];
    breath.implicit_target_a = [TARGET_LOCATION_DATABASE, 0, 0];
    breath.implicit_target_b = [ENEMY_AOE_AT_DEST, 0, 0];
    breath.radius_index = [RADIUS_30, 0, 0];
    breath.effect_trigger_spell = [0, NEXT_BREATH, 0];
    breath.spell_visual = 4919;
    breath.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut next = self_aura(NEXT_BREATH, 0);
    next.spell_visual = 4880;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_spell_radius(RADIUS_30, 30.0);
        dbc.push_spell_range(RANGE_ANYWHERE, 0.0, 50_000.0);
    });
    let map_id = fixture.map().sim.map_id;
    let mut store = spells::SpellStore::from_templates([breath, next]);
    store.insert_target_position(
        BREATH,
        spells::SpellTargetPosition {
            map: map_id,
            x: 10.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        },
    );
    fixture.map().sim.spell_store = std::sync::Arc::new(store);
    let player = mage(&mut fixture, &[BREATH]);
    let [first, second] = two_enemies(&mut fixture, [9.0, 11.0]);
    let _ = fixture.drain_packets(player);

    cast_state::execute_cast(fixture.map(), player, BREATH, first, 0, None, None, true);

    let packets = fixture.drain_packets(player);
    let gos = |spell: u32| -> Vec<Vec<u64>> {
        packets
            .iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body } if *opcode == wire::opcodes::SMSG_SPELL_GO => {
                    match wire::messages::parse_server(opcode.get(), body) {
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == spell => {
                            Some(go.hits)
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    };
    let mut struck = gos(BREATH);
    for hits in &mut struck {
        hits.sort_unstable();
    }
    let mut both = vec![first.raw(), second.raw()];
    both.sort_unstable();
    assert_eq!(
        struck,
        vec![both],
        "the blast strikes both enemies around its spot"
    );
    assert_eq!(
        gos(NEXT_BREATH).len(),
        1,
        "and the trigger slot casts the next Breath exactly once"
    );
}

/// Poison Cloud (12766) as `spell_template` holds it: a periodic nature-damage aura on the
/// enemies around the caster (`TARGET_LOCATION_CASTER_SRC` → `ENEMY_AOE_AT_SRC_LOC`, 8 yards) and
/// a `SUMMON_WILD` of creature 8506 at `TARGET_LOCATION_CASTER_DEST`. The summon's implicit type is
/// `TARGET_TYPE_LOCATION_DEST`: it runs once, at the cast's destination, never once per poisoned
/// enemy.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:604-608,
/// `AddDestExecution`) → `Spell::_handle_immediate_phase` (:3462-3463) →
/// `Spell::DoAllTargetlessEffects(true)` (:1509-1517)
#[tokio::test]
async fn poison_clouds_summon_runs_once_however_many_enemies_it_poisons() {
    const POISON_CLOUD: u32 = 12_766;
    const NPC_SUMMONED: u32 = 8_506;
    /// `SpellRadius.dbc` row 14 (8 yards).
    const RADIUS_8: u32 = 14;
    /// `SPELL_AURA_PERIODIC_DAMAGE`.
    const AURA_PERIODIC_DAMAGE: u32 = 3;
    let mut cloud = spell(POISON_CLOUD);
    cloud.school = 3;
    cloud.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    cloud.attributes_ex = 136;
    cloud.effect = [EFFECT_APPLY_AURA, EFFECT_SUMMON_WILD, 0];
    cloud.apply_aura = [AURA_PERIODIC_DAMAGE, 0, 0];
    cloud.amplitude = [5000, 0, 0];
    cloud.base_points = [49, 0, 0];
    cloud.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, TARGET_LOCATION_CASTER_DEST, 0];
    cloud.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    cloud.radius_index = [RADIUS_8, 0, 0];
    cloud.misc_value = [0, i32::try_from(NPC_SUMMONED).unwrap_or(0), 0];
    cloud.spell_visual = 761;
    cloud.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new()
        .with_spells([cloud])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_8, 8.0));
    let player = mage(&mut fixture, &[POISON_CLOUD]);
    let [first, second] = two_enemies(&mut fixture, [3.0, -3.0]);

    cast_state::execute_cast(
        fixture.map(),
        player,
        POISON_CLOUD,
        player,
        0,
        None,
        None,
        true,
    );

    assert!(
        has_aura(&mut fixture, first, POISON_CLOUD) && has_aura(&mut fixture, second, POISON_CLOUD),
        "the cloud poisons both enemies"
    );
    let summoned = fixture
        .map()
        .sim
        .summons
        .requested
        .iter()
        .filter(|request| request.entry == NPC_SUMMONED)
        .count();
    assert_eq!(summoned, 1, "and summons its creature exactly once");
}

/// An effect sweeping the caster's party around it (the caster among them, alone here) beside a
/// `TARGET_UNIT_CASTER` effect: upstream's `AddUnitTarget` merges both into the caster's one
/// `TargetInfo`, so one `DoAllEffectOnTarget` lands both on it and the caster's holder carries both
/// slots.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:917-925, the
/// found-in-list merge) → `Spell::DoAllEffectOnTarget`
#[tokio::test]
async fn a_caster_swept_by_one_effect_and_named_by_another_takes_both_in_one_landing() {
    const SPELL_ID: u32 = 90_106;
    /// `TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC`.
    const PARTY_AOE_AT_SRC: u32 = 33;
    let mut both = spell(SPELL_ID);
    both.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    both.apply_aura = [AURA_DUMMY, AURA_DUMMY, 0];
    both.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, TARGET_UNIT_CASTER, 0];
    both.implicit_target_b = [PARTY_AOE_AT_SRC, 0, 0];
    both.radius_index = [RADIUS_15, 0, 0];
    both.spell_visual = 254;
    let mut fixture = TestMap::new()
        .with_spells([both])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0));
    let caster = mage(&mut fixture, &[SPELL_ID]);

    cast_state::execute_cast(fixture.map(), caster, SPELL_ID, caster, 0, None, None, true);

    assert_eq!(
        landed_slots(&mut fixture, caster, SPELL_ID),
        0b11,
        "the caster's one landing carries both slots"
    );
}

/// A projectile an aura triggered keeps that aura through its flight: at impact its stun still
/// files under the triggered diminishing bucket (`m_triggeredByAuraSpell != nullptr`), not the
/// controlled one. The `Spell` that `handle_delayed` finishes is the one the aura started, its
/// `m_triggeredByAuraSpell` intact.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3393-3416) →
/// `Spell::DoSpellHitOnUnit`, `Spell::AddUnitTarget` (:1027-1036, `GetDiminishingReturnsGroupForSpell
/// (m_spellInfo, m_triggeredByAuraSpell != nullptr || ...)`)
#[tokio::test]
async fn an_aura_triggered_projectile_stun_lands_in_the_triggered_bucket() {
    const STUN: u32 = 90_140;
    const PROC_AURA: u32 = 90_141;
    /// A 5-second `SpellDuration.dbc` row.
    const FIVE_SECONDS: u32 = 7;
    /// `MECHANIC_STUN`.
    const MECHANIC_STUN: u32 = 12;
    let mut stun = spell(STUN);
    stun.speed = 20.0;
    stun.mechanic = MECHANIC_STUN;
    stun.effect = [EFFECT_APPLY_AURA, 0, 0];
    stun.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
    stun.implicit_target_a = [spells::TARGET_UNIT_ENEMY, 0, 0];
    stun.duration_index = FIVE_SECONDS;
    stun.spell_visual = 254;
    let mut fixture = dbc_rows(TestMap::new().with_spells([stun])).with_dbc(|dbc| {
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(FIVE_SECONDS),
                duration: 5_000,
                duration_per_level: 0,
                max_duration: 5_000,
            });
    });
    let caster = mage(&mut fixture, &[]);
    let [foe, _] = two_enemies(&mut fixture, [10.0, 400.0]);

    // A proc's launch: the triggering aura is scoped around the cast and dropped once it returns,
    // long before the projectile lands.
    fixture
        .map()
        .sim
        .cast
        .triggered_by_aura
        .insert((caster, STUN), PROC_AURA);
    fixture.map().sim.cast.ignore_hit_calculation = true;
    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), caster, STUN, foe, 0, None, None, true);
    fixture
        .map()
        .sim
        .cast
        .triggered_by_aura
        .remove(&(caster, STUN));
    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));
    fixture.map().sim.cast.ignore_hit_calculation = false;

    let level = |fixture: &mut TestMap, group| {
        fixture
            .map()
            .sim
            .aura
            .diminishing
            .level(foe, group, false, Instant::now().into_std())
    };
    assert!(
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .any(|aura| aura.spell == STUN),
        "the stun landed"
    );
    assert_eq!(
        level(&mut fixture, spells::DiminishingGroup::TriggerStun),
        spells::DIMINISHING_LEVEL_2,
        "the triggered stun bucket counted the hit"
    );
    assert_eq!(
        level(&mut fixture, spells::DiminishingGroup::ControlStun),
        spells::DIMINISHING_LEVEL_1,
        "the controlled stun bucket did not"
    );
}

/// A cast started from inside a trigger-spell child — a script's own `CastSpell` that passes no
/// `triggeredBy` — has no trigger parent: `triggeredBy` belongs to the one `Spell` the trigger
/// effect built, so the aura the nested cast applies records none, while the child's own aura
/// records the spell whose trigger effect launched it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1469-1492, `new Spell(this,
/// spellInfo, triggeredFlags, originalCaster, triggeredBy)` with `triggeredBy = nullptr` unless
/// passed), classic/src/game/Spells/SpellEffects.cpp `Spell::EffectTriggerSpell` (:1642)
#[tokio::test]
async fn a_cast_nested_in_a_triggered_child_has_no_trigger_parent() {
    const PARENT: u32 = 90_170;
    const CHILD: u32 = 90_171;
    const MARK: u32 = 90_172;
    struct CastsMark;
    impl crate::scripts::SpellScript for CastsMark {
        fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, caster: ObjectGuid) {
            ctx.creature_cast_triggered_at_self(caster, MARK);
        }
    }
    let mut parent = spell(PARENT);
    parent.effect = [EFFECT_TRIGGER_SPELL, 0, 0];
    parent.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    parent.effect_trigger_spell = [CHILD, 0, 0];
    let mut fixture = TestMap::new()
        .with_spells([parent, self_aura(CHILD, 0), self_aura(MARK, 0)])
        .with_spell_scripts([(
            CHILD,
            Box::new(CastsMark) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let caster = mage(&mut fixture, &[]);
    let parents = |fixture: &mut TestMap, spell: u32| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .filter(|aura| aura.spell == spell)
            .map(|aura| aura.triggered_by)
            .collect::<Vec<_>>()
    };

    cast_state::execute_cast(fixture.map(), caster, PARENT, caster, 0, None, None, true);

    assert_eq!(
        parents(&mut fixture, CHILD),
        vec![Some(PARENT)],
        "the trigger effect's child records its parent"
    );
    assert_eq!(
        parents(&mut fixture, MARK),
        vec![None],
        "a cast the child's script starts records none"
    );
}

/// What a projectile's delayed destination and gameobject executions see of the `Spell` that
/// launched them: `(trigger parent, triggering aura, casting object)`.
type HeardLanding = (Option<u32>, Option<u32>, ObjectGuid);

/// Records, from each effect run and each object landing of its spell, what
/// [`HeardLanding`] holds at that moment.
struct LandingRecorder {
    spell: u32,
    heard: std::sync::Arc<parking_lot::Mutex<Vec<HeardLanding>>>,
}

impl LandingRecorder {
    fn record(&self, ctx: &super::ScriptCtx<'_>, caster: ObjectGuid) {
        let cast = &ctx.task.sim.cast;
        self.heard.lock().push((
            cast.triggered_by,
            cast.triggered_by_aura.get(&(caster, self.spell)).copied(),
            ctx.task.casting_object(caster),
        ));
    }
}

impl crate::scripts::SpellScript for LandingRecorder {
    fn on_effect_execute(
        &self,
        ctx: &mut super::ScriptCtx<'_>,
        caster: ObjectGuid,
        _eff_index: usize,
    ) {
        self.record(ctx, caster);
    }
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, caster: ObjectGuid) {
        self.record(ctx, caster);
    }
}

/// A projectile an aura triggered from a game object keeps that aura, its trigger parent and its
/// casting object through the flight to its destination and to its gameobject target: the `Spell`
/// `handle_delayed` finishes there is the one the aura started, `m_triggeredBySpellInfo`,
/// `m_triggeredByAuraSpell` and `m_trueCaster` intact — not whatever cast happens to be in scope
/// when the flight ends.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3385-3391, the
/// `m_destTargetInfo` arm; :3418-3427, the `m_UniqueGOTargetInfo` arm)
#[tokio::test]
async fn an_aura_triggered_projectiles_dest_and_object_landings_keep_their_trigger() {
    const LOBBED: u32 = 90_145;
    const THROWN: u32 = 90_146;
    const PROC_AURA: u32 = 90_147;
    /// `TARGET_LOCATION_CASTER_DEST`.
    const LOCATION_CASTER_DEST: u32 = 18;
    /// `TARGET_GAMEOBJECT`.
    const TARGET_GAMEOBJECT: u32 = 23;
    let projectile = |id: u32, mode: u32| {
        let mut projectile = spell(id);
        projectile.speed = 10.0;
        projectile.effect = [EFFECT_DUMMY, 0, 0];
        projectile.implicit_target_a = [mode, 0, 0];
        projectile
    };
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorder = |spell: u32| {
        Box::new(LandingRecorder {
            spell,
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = TestMap::new()
        .with_spells([
            projectile(LOBBED, LOCATION_CASTER_DEST),
            projectile(THROWN, TARGET_GAMEOBJECT),
        ])
        .with_spell_scripts([(LOBBED, recorder(LOBBED)), (THROWN, recorder(THROWN))]);
    let caster = mage(&mut fixture, &[]);
    let source = fixture.spawn_gameobject(|object| object.position.x = 1.0);
    let target = fixture.spawn_gameobject(|object| {
        object.entry = 2;
        object.go_type = crate::entities::go_type::GOOBER;
        object.position.x = 20.0;
    });
    // The aura's launch: its trigger parent, the aura itself and the object it is cast from are
    // scoped around the cast and dropped once it returns, long before either flight ends.
    let launch = |fixture: &mut TestMap, spell: u32, target: ObjectGuid| {
        let cast = &mut fixture.map().sim.cast;
        cast.triggered_by_aura.insert((caster, spell), PROC_AURA);
        cast.casting_object = Some(cast_state::CastingObject {
            caster,
            spell,
            object: source,
            true_caster: true,
        });
        cast.dests.insert(caster, (20.0, 0.0, 0.0));
        cast_state::execute_cast(fixture.map(), caster, spell, target, 0, None, None, true);
        let cast = &mut fixture.map().sim.cast;
        cast.triggered_by_aura.remove(&(caster, spell));
        cast.casting_object = None;
        cast.dests.remove(&caster);
    };
    launch(&mut fixture, LOBBED, caster);
    launch(&mut fixture, THROWN, target);
    assert!(
        heard.lock().is_empty(),
        "nothing has landed while both projectiles are in the air"
    );

    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));

    assert_eq!(
        *heard.lock(),
        vec![(Some(PROC_AURA), Some(PROC_AURA), source); 4],
        "the destination and the object landing — each one's effect and its `OnHit` — see the \
         aura, its spell as their parent, and the object they were cast from"
    );
}

/// Seeds the cast's script value as it goes off, and records what each effect run and each
/// `OnHit` of the cast reads back.
struct ScriptValueRecorder {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<u64>>>,
}

impl crate::scripts::SpellScript for ScriptValueRecorder {
    fn on_cast(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.set_cast_value(7);
    }
    fn on_effect_execute(
        &self,
        ctx: &mut super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        _eff_index: usize,
    ) {
        self.heard.lock().push(ctx.cast_value());
    }
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        self.heard.lock().push(ctx.cast_value());
    }
}

/// A projectile's script value outlives its flight: an `OnEffectExecute` or `OnHit` that runs on
/// a struck unit or at the destination when the projectile lands reads the value the cast set as
/// it went off. The `Spell` `handle_delayed` finishes is the one that set it; the port dropped the
/// value when the cast finished at launch, and the landing read `0`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3385-3416) on the
/// launching `Spell`, `m_scriptValue` intact
#[tokio::test]
async fn a_projectiles_landing_reads_the_script_value_its_cast_set() {
    const BOLT: u32 = 90_148;
    const LOBBED: u32 = 90_149;
    /// `TARGET_LOCATION_CASTER_DEST`.
    const LOCATION_CASTER_DEST: u32 = 18;
    let projectile = |id: u32, mode: u32| {
        let mut projectile = spell(id);
        projectile.speed = 10.0;
        projectile.effect = [EFFECT_DUMMY, 0, 0];
        projectile.implicit_target_a = [mode, 0, 0];
        projectile.range_index = RANGE_30;
        projectile
    };
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorder = || {
        Box::new(ScriptValueRecorder {
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = friendly_players(TestMap::new().with_spells([
        projectile(BOLT, TARGET_UNIT_ENEMY),
        projectile(LOBBED, LOCATION_CASTER_DEST),
    ]))
    .with_spell_scripts([(BOLT, recorder()), (LOBBED, recorder())]);
    let caster = mage(&mut fixture, &[]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.position.x = 20.0;
    });
    fixture.map().sim.cast.ignore_hit_calculation = true;
    cast_state::cast_triggered_at_unit(fixture.map(), caster, BOLT, foe);
    fixture
        .map()
        .sim
        .cast
        .dests
        .insert(caster, (20.0, 0.0, 0.0));
    cast_state::cast_triggered_untargeted(fixture.map(), caster, LOBBED);
    fixture.map().sim.cast.dests.remove(&caster);
    assert!(
        heard.lock().is_empty(),
        "nothing has landed while both projectiles are in the air"
    );

    // Act
    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));

    // Assert
    assert_eq!(
        *heard.lock(),
        vec![7; 4],
        "each landing's effect and `OnHit` read the value the cast set"
    );
}

/// A test script whose cast sets its value to 7 and whose `OnHit` records the value it reads and
/// counts it up by one.
struct ScriptValueCounter {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<u64>>>,
}

impl crate::scripts::SpellScript for ScriptValueCounter {
    fn on_cast(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.set_cast_value(7);
    }
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        let value = ctx.cast_value();
        self.heard.lock().push(value);
        ctx.set_cast_value(value + 1);
    }
}

/// A projectile's landings share ONE script value: an `OnHit` write on the bolt that lands first
/// is what the cast's later bolts read, as upstream's one `m_scriptValue` on the `Spell` that
/// `handle_delayed` finishes. The port copied the value into each landing at launch, so every
/// bolt read the launch value.
///
/// upstream: classic/src/game/Spells/Spell.h `Spell::m_scriptValue`, read and written by
/// `Spell::handle_delayed` (:3385-3416) for each due `TargetInfo` on the same `Spell`
#[tokio::test]
async fn a_projectiles_landings_share_one_script_value() {
    const VOLLEY: u32 = 90_150;
    let mut volley = spell(VOLLEY);
    volley.speed = 10.0;
    volley.effect = [EFFECT_DUMMY, 0, 0];
    volley.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    volley.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    volley.radius_index = [RADIUS_15, 0, 0];
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture = friendly_players(TestMap::new().with_spells([volley]))
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0))
        .with_spell_scripts([(
            VOLLEY,
            Box::new(ScriptValueCounter {
                heard: std::sync::Arc::clone(&heard),
            }) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let caster = mage(&mut fixture, &[]);
    for x in [5.0, 10.0] {
        fixture.spawn_creature(|creature| {
            creature.faction = FOE_TEMPLATE;
            creature.level = 60;
            creature.position.x = x;
        });
    }
    fixture.map().sim.cast.ignore_hit_calculation = true;
    cast_state::cast_triggered_untargeted(fixture.map(), caster, VOLLEY);
    assert!(heard.lock().is_empty(), "both bolts are in the air");

    // Act
    let launched = Instant::now();
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(700));
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));

    // Assert
    assert_eq!(
        *heard.lock(),
        vec![7, 8],
        "the second bolt reads what the first one's `OnHit` wrote"
    );
    assert!(
        fixture.map().sim.cast.flight_script_values.is_empty(),
        "the shared value goes once the last bolt has landed"
    );
}

/// A test script whose cast sets its value to 7, whose `OnHit` counts it up by one, and whose
/// `OnSuccessfulFinish` records the value it reads.
struct FinishReadsTheLandings {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<u64>>>,
}

impl crate::scripts::SpellScript for FinishReadsTheLandings {
    fn on_cast(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.set_cast_value(7);
    }
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        let value = ctx.cast_value();
        ctx.set_cast_value(value + 1);
    }
    fn on_successful_finish(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        self.heard.lock().push(ctx.cast_value());
    }
}

/// A projectile cast finishes once its last landing is in, not at launch: `Spell::cast` leaves a
/// delayed spell `SPELL_STATE_TRAVELING`, and only `handle_delayed`, with every target processed,
/// runs the finish phase and `Spell::finish(true)`. Its `OnSuccessfulFinish` therefore runs once,
/// after every bolt's `OnHit`, and reads the script value they wrote.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3427-3434, "All targets
/// passed - need finish phase") → `Spell::finish` (:3725-3811, `OnSuccessfulFinish`)
#[tokio::test]
async fn a_projectiles_finish_waits_for_its_last_landing() {
    const VOLLEY: u32 = 90_151;
    let mut volley = spell(VOLLEY);
    volley.speed = 10.0;
    volley.effect = [EFFECT_DUMMY, 0, 0];
    volley.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    volley.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    volley.radius_index = [RADIUS_15, 0, 0];
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let mut fixture = friendly_players(TestMap::new().with_spells([volley]))
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0))
        .with_spell_scripts([(
            VOLLEY,
            Box::new(FinishReadsTheLandings {
                heard: std::sync::Arc::clone(&heard),
            }) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let caster = mage(&mut fixture, &[]);
    for x in [5.0, 10.0] {
        fixture.spawn_creature(|creature| {
            creature.faction = FOE_TEMPLATE;
            creature.level = 60;
            creature.position.x = x;
        });
    }
    fixture.map().sim.cast.ignore_hit_calculation = true;
    cast_state::cast_triggered_untargeted(fixture.map(), caster, VOLLEY);
    assert!(
        heard.lock().is_empty(),
        "the cast has not finished while its bolts are in the air"
    );

    let launched = Instant::now();
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(700));
    assert!(
        heard.lock().is_empty(),
        "nor once only the first bolt has landed"
    );
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));

    assert_eq!(
        *heard.lock(),
        vec![9],
        "it finishes once, after both bolts, reading what their `OnHit`s wrote"
    );
    assert!(
        fixture.map().sim.cast.script_values.is_empty(),
        "and its script value goes with it"
    );
}

/// A projectile sweeping the enemies around its caster (15 yards) with a 100-mana gain on the
/// caster.
fn projectile_with_a_caster_gain(id: u32) -> SpellTemplate {
    let mut volley = spell(id);
    volley.school = 1;
    volley.speed = 20.0;
    volley.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_ENERGIZE, 0];
    volley.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, TARGET_UNIT_CASTER, 0];
    volley.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    volley.radius_index = [RADIUS_15, 0, 0];
    volley.base_points = [9, 99, 0];
    volley.base_dice = [1, 1, 0];
    volley.die_sides = [1, 1, 0];
    volley.spell_visual = 254;
    volley
}

/// A projectile striking two enemies with a mana gain on its caster. The caster's own entry has no
/// flight (`timeDelay` 0) and is processed at once, so the mana lands exactly once, not once per
/// bolt that arrives.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:966-981, `timeDelay` 0
/// for the caster) → `Spell::_handle_immediate_phase` (:3476-3484, "process self immediately")
#[tokio::test]
async fn a_projectiles_caster_side_effect_lands_once_however_many_bolts_strike() {
    const VOLLEY: u32 = 90_107;
    let mut volley = projectile_with_a_caster_gain(VOLLEY);
    volley.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new()
        .with_spells([volley])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0));
    let player = mage(&mut fixture, &[VOLLEY]);
    if let Some(Entity::Player(mage)) = fixture.map().sim.map.get_mut(player) {
        mage.power = 500;
    }
    let [first, second] = two_enemies(&mut fixture, [5.0, -8.0]);

    cast_state::execute_cast(fixture.map(), player, VOLLEY, player, 0, None, None, true);
    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));

    let health = |fixture: &mut TestMap, unit: ObjectGuid| {
        fixture.map().sim.map.get(unit).map_or(0, Entity::health)
    };
    assert!(
        health(&mut fixture, first) < 100_000 && health(&mut fixture, second) < 100_000,
        "both bolts strike"
    );
    assert_eq!(
        mana(&mut fixture, player),
        600,
        "and the caster gains its mana once"
    );
}

/// The same projectile with both enemies evading: every unit entry misses, yet the caster's own
/// entry is struck, so its mana gain still lands.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3476-3484) +
/// `Spell::DoAllEffectOnTarget`
#[tokio::test]
async fn a_projectile_every_enemy_avoided_still_lands_its_caster_side_effect() {
    const VOLLEY: u32 = 90_108;
    let mut fixture = TestMap::new()
        .with_spells([projectile_with_a_caster_gain(VOLLEY)])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0));
    let player = mage(&mut fixture, &[VOLLEY]);
    if let Some(Entity::Player(mage)) = fixture.map().sim.map.get_mut(player) {
        mage.power = 500;
    }
    let enemies = two_enemies(&mut fixture, [5.0, -8.0]);
    for enemy in enemies {
        fixture
            .map()
            .sim
            .melee
            .evade_timer
            .insert(enemy, Instant::now() + Duration::from_secs(10));
    }

    cast_state::execute_cast(fixture.map(), player, VOLLEY, player, 0, None, None, true);
    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));

    assert_eq!(
        mana(&mut fixture, player),
        600,
        "the caster's own entry gains its mana"
    );
}

/// A test script that records each miss its cast's targets hand `OnHit(missInfo)`, and each
/// `OnSuccessfulFinish`.
struct MissAndFinishRecorder {
    misses: std::sync::Arc<parking_lot::Mutex<Vec<spells::SpellMiss>>>,
    finishes: std::sync::Arc<parking_lot::Mutex<u32>>,
}

impl crate::scripts::SpellScript for MissAndFinishRecorder {
    fn on_miss(
        &self,
        _ctx: &mut super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        miss: spells::SpellMiss,
    ) {
        self.misses.lock().push(miss);
    }
    fn on_successful_finish(&self, _ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        *self.finishes.lock() += 1;
    }
}

/// A projectile's avoided targets fly like its struck ones: `AddUnitTarget` gives every
/// `TargetInfo` its `timeDelay` whatever it rolled, and `handle_delayed` runs the miss arm of
/// `DoAllEffectOnTarget` (`OnHit(missInfo)`, the reactives and avoidance procs, the AI's
/// `SpellHit`) only once that delay is in, and the cast's finish only after the last of them. A
/// volley that strikes an enemy 5 yards off and is evaded by one 10 yards off therefore hears the
/// miss a second after the launch, and finishes then, not when the near bolt lands.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:964-978),
/// `Spell::handle_delayed` (:3393-3434), `Spell::DoAllEffectOnTarget` (:1219-1230, :1320-1324)
#[tokio::test]
async fn a_projectiles_avoiders_hear_the_miss_when_their_bolt_arrives() {
    const VOLLEY: u32 = 90_161;
    let mut volley = spell(VOLLEY);
    volley.speed = 10.0;
    volley.effect = [EFFECT_APPLY_AURA, 0, 0];
    volley.apply_aura = [AURA_DUMMY, 0, 0];
    volley.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    volley.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    volley.radius_index = [RADIUS_15, 0, 0];
    volley.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let misses = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let mut fixture = TestMap::new()
        .with_spells([volley])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0))
        .with_spell_scripts([(
            VOLLEY,
            Box::new(MissAndFinishRecorder {
                misses: std::sync::Arc::clone(&misses),
                finishes: std::sync::Arc::clone(&finishes),
            }) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let player = mage(&mut fixture, &[VOLLEY]);
    let [_, evader] = two_enemies(&mut fixture, [5.0, 10.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(30));

    cast_state::execute_cast(fixture.map(), player, VOLLEY, player, 0, None, None, true);
    let launched = Instant::now();
    assert!(
        misses.lock().is_empty(),
        "the evader's bolt is still in the air at the launch"
    );

    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(700));
    assert!(
        misses.lock().is_empty(),
        "the near bolt is in, the far one is not"
    );
    assert_eq!(*finishes.lock(), 0, "so the cast has not finished");

    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));
    assert_eq!(
        *misses.lock(),
        vec![spells::SpellMiss::EVADE],
        "the far bolt arrives and is evaded"
    );
    assert_eq!(*finishes.lock(), 1, "and the cast finishes once, after it");
}

/// A projectile every target avoided still flies: with nothing struck, `Spell::cast` still leaves
/// it `SPELL_STATE_TRAVELING`, and `handle_delayed` runs each avoider's miss arm and then the
/// finish once their flights are in. A bolt evaded 10 yards off at speed 10 hears its miss and
/// cancels its caster's swing (`SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT`, in `Spell::finish`) a
/// second after the launch, not at it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3302-3306),
/// `Spell::handle_delayed` (:3393-3434), `Spell::finish` (:3792-3802)
#[tokio::test]
async fn a_projectile_every_target_avoided_finishes_when_its_bolt_arrives() {
    use wire::opcodes::SMSG_CANCEL_COMBAT;
    const BOLT: u32 = 90_162;
    /// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (`Attributes` bit 20).
    const CANCELS_AUTO_ATTACK: u32 = 0x0010_0000;
    let mut bolt = spell(BOLT);
    bolt.speed = 10.0;
    bolt.effect = [EFFECT_APPLY_AURA, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.apply_aura = [AURA_DUMMY, 0, 0];
    bolt.attributes |= CANCELS_AUTO_ATTACK;
    bolt.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let misses = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let mut fixture = TestMap::new().with_spells([bolt]).with_spell_scripts([(
        BOLT,
        Box::new(MissAndFinishRecorder {
            misses: std::sync::Arc::clone(&misses),
            finishes: std::sync::Arc::clone(&finishes),
        }) as Box<dyn crate::scripts::SpellScript>,
    )]);
    let player = mage(&mut fixture, &[BOLT]);
    let [evader, _] = two_enemies(&mut fixture, [10.0, -40.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(30));
    let _ = fixture.drain_packets(player);
    let cancels = |fixture: &mut TestMap| {
        fixture
            .sent_opcodes(player)
            .into_iter()
            .filter(|&opcode| opcode == SMSG_CANCEL_COMBAT)
            .count()
    };

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, BOLT, evader, 0, None, None, true);
    let launched = Instant::now();
    assert!(misses.lock().is_empty(), "the bolt is in the air");
    assert_eq!(cancels(&mut fixture), 0, "and the cast has not finished");
    assert_eq!(*finishes.lock(), 0, "nor run its `OnSuccessfulFinish`");

    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));
    assert_eq!(
        *misses.lock(),
        vec![spells::SpellMiss::EVADE],
        "the bolt arrives and is evaded"
    );
    assert_eq!(cancels(&mut fixture), 1, "and the cast finishes after it");
    assert_eq!(
        *finishes.lock(),
        1,
        "its `OnSuccessfulFinish` runs once, with nothing struck"
    );
}

/// A cast every target avoided still finishes successfully: `Spell::finish(true)` runs
/// `OnSuccessfulFinish` whatever the targets rolled, so a script's finish hook (Goblin Jumper
/// Cables firing its fail spell, Improved Sap restealthing) is heard on an all-missed cast too, and
/// the cast's script value goes with it rather than waiting for the next cast to overwrite it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3725-3766, `OnSuccessfulFinish`
/// after the discount refund, with no hit test)
#[tokio::test]
async fn an_instant_every_target_avoided_still_runs_its_successful_finish() {
    const BOLT: u32 = 90_163;
    let mut bolt = spell(BOLT);
    bolt.effect = [EFFECT_APPLY_AURA, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.apply_aura = [AURA_DUMMY, 0, 0];
    bolt.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let misses = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let mut fixture = TestMap::new().with_spells([bolt]).with_spell_scripts([(
        BOLT,
        Box::new(MissAndFinishRecorder {
            misses: std::sync::Arc::clone(&misses),
            finishes: std::sync::Arc::clone(&finishes),
        }) as Box<dyn crate::scripts::SpellScript>,
    )]);
    let player = mage(&mut fixture, &[BOLT]);
    let [evader, _] = two_enemies(&mut fixture, [10.0, -40.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(30));
    // The value an earlier hook of this cast left for the finish to read.
    fixture
        .map()
        .sim
        .cast
        .script_values
        .insert((player, BOLT), 3);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, BOLT, evader, 0, None, None, true);

    assert_eq!(
        *misses.lock(),
        vec![spells::SpellMiss::EVADE],
        "the only target evades"
    );
    assert_eq!(
        *finishes.lock(),
        1,
        "yet the cast's `OnSuccessfulFinish` runs once"
    );
    assert!(
        !fixture
            .map()
            .sim
            .cast
            .script_values
            .contains_key(&(player, BOLT)),
        "and its script value goes with the finished cast"
    );
}

/// A projectile finisher spends its combo points in `Spell::finish`, once its bolt is in, not as
/// it leaves the rogue's hands: the caster's own entry (its self-haste) is processed at the launch,
/// but the points stay banked on the target until the finish runs after the last landing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786, "Clear combo at
/// finish state"), reached from `Spell::handle_delayed` (:3427-3434)
#[tokio::test]
async fn a_projectile_finisher_spends_its_points_when_its_bolt_is_in() {
    const FINISHER: u32 = 90_164;
    let mut finisher = hostile_finisher(FINISHER);
    finisher.speed = 10.0;
    let mut fixture = dbc_rows(TestMap::new().with_spells([finisher]));
    let rogue = mage(&mut fixture, &[FINISHER]);
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 10.0;
    });
    fixture.map().sim.combo.insert(rogue, (enemy, 3));
    fixture.map().sim.cast.ignore_hit_calculation = true;

    cast_state::execute_cast(fixture.map(), rogue, FINISHER, enemy, 0, None, None, true);
    let launched = Instant::now();
    assert!(
        has_aura(&mut fixture, rogue, FINISHER),
        "the caster's own entry lands at the launch"
    );
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        Some((enemy, 3)),
        "but the points stay banked while the bolt is in the air"
    );

    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));
    assert!(
        fixture.map().sim.map.get(enemy).map_or(0, Entity::health) < 1000,
        "the bolt strikes"
    );
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        None,
        "and the finish spends the points"
    );
}

/// A projectile finisher striking two enemies keeps its points banked until the far bolt is in:
/// the finish runs once, after the last landing, not when the primary target's bolt arrives.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3427-3434) →
/// `Spell::finish` (:3768-3786)
#[tokio::test]
async fn a_projectile_finisher_spends_its_points_after_its_last_bolt() {
    const FINISHER: u32 = 90_165;
    let mut finisher = spell(FINISHER);
    finisher.speed = 10.0;
    finisher.school = 1;
    finisher.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    // Every enemy within 15 yards: the primary 5 yards off, the other 10 yards off.
    finisher.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    finisher.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
    finisher.radius_index = [RADIUS_15, 0, 0];
    finisher.base_points = [9, 0, 0];
    finisher.base_dice = [1, 0, 0];
    finisher.die_sides = [1, 0, 0];
    finisher.range_index = RANGE_30;
    finisher.attributes_ex |= FINISHING_MOVE;
    let mut fixture = dbc_rows(TestMap::new().with_spells([finisher]))
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0));
    let rogue = mage(&mut fixture, &[FINISHER]);
    let [near, far] = two_enemies(&mut fixture, [5.0, 10.0]);
    fixture.map().sim.combo.insert(rogue, (near, 3));
    fixture.map().sim.cast.ignore_hit_calculation = true;

    cast_state::execute_cast(fixture.map(), rogue, FINISHER, near, 0, None, None, true);
    let launched = Instant::now();
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(700));
    let health = |fixture: &mut TestMap, unit: ObjectGuid| {
        fixture.map().sim.map.get(unit).map_or(0, Entity::health)
    };
    assert!(
        health(&mut fixture, near) < 100_000 && health(&mut fixture, far) == 100_000,
        "the near bolt is in, the far one is not"
    );
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        Some((near, 3)),
        "so the cast has not finished and the points are still banked"
    );

    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_secs(5));
    assert!(health(&mut fixture, far) < 100_000, "the far bolt strikes");
    assert_eq!(
        fixture.map().sim.combo.get(&rogue).copied(),
        None,
        "and the finish spends the points"
    );
}

/// A `TRIGGERED_CHANNEL_ONLY` cast with a cast time runs its bar unseen and then only opens its
/// channel: no `SMSG_SPELL_START` when it begins, no reagent asked for when it begins or ends, the
/// mana paid when it completes, no `SMSG_SPELL_GO`, no effect landed and no cooldown started. The
/// caster need not know the spell — it is the server's own `CastSpell`, never a client packet.
///
/// Live: a Ritual of Summoning helper channels 698 (5 s cast, 300 mana, a Soul Shard).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151-5167),
/// `Spell::IgnoreItemRequirements` (:6406), `Spell::SendSpellStart` (:3904),
/// `Spell::SendSpellCooldown` (:3513), `Spell::IsNeedSendToClient` (:7098)
#[tokio::test]
async fn a_timed_channel_only_cast_runs_unseen_and_opens_only_its_channel() {
    const RITUAL: u32 = 30_001;
    const SHARD: u32 = 30_002;
    /// A 600-second `SpellDuration.dbc` row.
    const TEN_MINUTES: u32 = 6;
    let mut ritual = self_aura(RITUAL, 0);
    ritual.mana_cost = 100;
    ritual.reagents[0] = (SHARD, 1);
    ritual.casting_time_index = CAST_3S;
    ritual.duration_index = TEN_MINUTES;
    ritual.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    ritual.recovery_time = 3_600_000;
    let mut fixture = TestMap::new().with_spells([ritual]).with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(TEN_MINUTES),
                duration: 600_000,
                duration_per_level: 0,
                max_duration: 600_000,
            });
    });
    let helper = mage(&mut fixture, &[]);
    let _ = fixture.drain_packets(helper);

    fixture.map().cast_channel_only(helper, RITUAL, helper);

    assert!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&helper)
            .is_some_and(|cast| cast.channel_only),
        "the bar runs, with no shard carried and the spell unknown"
    );
    let opcodes = fixture.sent_opcodes(helper);
    assert!(
        !opcodes.contains(&wire::SMSG_SPELL_START),
        "nobody sees the bar: {opcodes:?}"
    );
    assert_eq!(mana(&mut fixture, helper), 1000, "nothing is paid yet");

    complete(&mut fixture, Instant::now() + Duration::from_millis(3100));

    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .channels
            .get(&helper)
            .map(|channel| channel.spell),
        Some(RITUAL),
        "the channel opens"
    );
    assert_eq!(mana(&mut fixture, helper), 900, "the mana is paid");
    assert!(
        !has_aura(&mut fixture, helper, RITUAL),
        "no effect lands — the channel's aura is masked out with the rest"
    );
    assert!(
        !fixture
            .map()
            .sim
            .cooldown_state
            .on_cooldown(helper, RITUAL, 0, Instant::now()),
        "no cooldown starts"
    );
    let opcodes = fixture.sent_opcodes(helper);
    assert!(
        !opcodes.contains(&wire::SMSG_SPELL_GO),
        "nobody sees the cast go: {opcodes:?}"
    );
}

/// A `TRIGGERED_CHANNEL_ONLY` cast is a successful cast like any other: `Spell::cast` hands it to
/// `handle_immediate`, which runs `Spell::finish(true)` at once for a spell that opened no channel
/// and leaves it for the channel's end for one that did (a ritual helper finished by
/// `Unit::FinishSpell`). Its `OnSuccessfulFinish` runs then, and so does the attribute-gated
/// auto-attack stop, whatever its masked-out effects did not land.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3344-3352, the immediate arm's
/// `handle_immediate()`), `Spell::handle_immediate` (:3375-3376), `Spell::finish` (:3725-3811),
/// classic/src/game/Entities/Unit.cpp `Unit::FinishSpell`
#[tokio::test]
async fn a_channel_only_cast_runs_its_successful_finish() {
    use wire::opcodes::SMSG_CANCEL_COMBAT;
    const INSTANT: u32 = 30_004;
    const RITUAL: u32 = 30_005;
    /// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (`Attributes` bit 20).
    const CANCELS_AUTO_ATTACK: u32 = 0x0010_0000;
    /// A 600-second `SpellDuration.dbc` row.
    const TEN_MINUTES: u32 = 6;
    let mut instant = self_aura(INSTANT, 0);
    instant.attributes |= CANCELS_AUTO_ATTACK;
    let mut ritual = self_aura(RITUAL, 0);
    ritual.casting_time_index = CAST_3S;
    ritual.duration_index = TEN_MINUTES;
    ritual.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let recorder = |finishes: &std::sync::Arc<parking_lot::Mutex<u32>>| {
        Box::new(MissAndFinishRecorder {
            misses: std::sync::Arc::new(parking_lot::Mutex::new(Vec::new())),
            finishes: std::sync::Arc::clone(finishes),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = TestMap::new()
        .with_spells([instant, ritual])
        .with_spell_scripts([
            (INSTANT, recorder(&finishes)),
            (RITUAL, recorder(&finishes)),
        ])
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_3S, 3000);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(TEN_MINUTES),
                    duration: 600_000,
                    duration_per_level: 0,
                    max_duration: 600_000,
                },
            );
        });
    let helper = mage(&mut fixture, &[]);
    let [enemy, _] = two_enemies(&mut fixture, [3.0, -40.0]);
    fixture.map().begin_attack(helper, enemy, Instant::now());
    let _ = fixture.drain_packets(helper);

    fixture.map().cast_channel_only(helper, INSTANT, helper);
    complete(&mut fixture, Instant::now() + Duration::from_millis(100));

    assert_eq!(
        *finishes.lock(),
        1,
        "the channel-only cast that opened no channel finishes as it goes off"
    );
    assert!(
        fixture.sent_opcodes(helper).contains(&SMSG_CANCEL_COMBAT),
        "and its finish stops the caster's swing"
    );

    fixture.map().cast_channel_only(helper, RITUAL, helper);
    complete(&mut fixture, Instant::now() + Duration::from_millis(3100));
    assert!(
        fixture.map().sim.cast.channels.contains_key(&helper),
        "the ritual's channel opens"
    );
    assert_eq!(*finishes.lock(), 1, "and its finish waits for the channel");

    fixture
        .map()
        .stop_channel(helper, super::ChannelStop::Completed);
    assert_eq!(
        *finishes.lock(),
        2,
        "the channel finished by `Unit::FinishSpell` finishes the cast"
    );
}

/// `TARGET_UNIT`, the neutral single-unit mode.
const TARGET_UNIT: u32 = 25;
/// `SPELL_ATTR_EX3_ONLY_ON_GHOSTS`. upstream: classic/src/game/Spells/SpellDefines.h (:150).
const ONLY_ON_GHOSTS: u32 = 0x0000_1000;

/// A dummy aura on implicit target A `mode`, carrying `ex3`.
fn marker(id: u32, mode: u32, ex3: u32) -> SpellTemplate {
    let mut marker = spell(id);
    marker.effect = [EFFECT_APPLY_AURA, 0, 0];
    marker.apply_aura = [AURA_DUMMY, 0, 0];
    marker.implicit_target_a = [mode, 0, 0];
    marker.attributes_ex3 = ex3;
    marker
}

/// A triggered cast of `spell` by `caster` at `target`: only `CheckCast(true)`'s triggered arms,
/// then `Spell::CheckTarget` decides who it lands on.
fn trigger(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
    cast_state::execute_cast(fixture.map(), caster, spell, target, 0, None, None, true);
}

/// `SPELL_ATTR_EX3_ONLY_ON_GHOSTS` in `Spell::CheckTarget`: a ghost-only spell reaching a living
/// unit passes it by, and still lands on a ghost — unless the effect names no target mode and was
/// filled from a `Targets` word that names a unit and neither an ally nor an enemy
/// (`neutralFlagFill`), which skips the ghost, line-of-sight and dead-target tests altogether.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6951-6954, :7031-7032),
/// `Spell::FillFromTargetFlags` (:7801-7809)
#[tokio::test]
async fn a_ghost_only_spell_passes_the_living_by_unless_its_flags_filled_it_neutrally() {
    const BY_MODE: u32 = 900_001;
    const BY_NEUTRAL_FLAG: u32 = 900_002;
    const BY_ENEMY_FLAG: u32 = 900_003;
    /// `TARGET_FLAG_UNIT` / `TARGET_FLAG_UNIT_ENEMY`. upstream: SpellTargetDefines.h (:96, :102).
    const TARGET_FLAG_UNIT: u32 = 0x0000_0002;
    const TARGET_FLAG_UNIT_ENEMY: u32 = 0x0000_0080;
    let by_mode = marker(BY_MODE, TARGET_UNIT, ONLY_ON_GHOSTS);
    let mut by_neutral_flag = marker(BY_NEUTRAL_FLAG, 0, ONLY_ON_GHOSTS);
    by_neutral_flag.targets = TARGET_FLAG_UNIT;
    let mut by_enemy_flag = marker(BY_ENEMY_FLAG, 0, ONLY_ON_GHOSTS);
    by_enemy_flag.targets = TARGET_FLAG_UNIT_ENEMY;
    let mut fixture =
        dbc_rows(TestMap::new().with_spells([by_mode, by_neutral_flag, by_enemy_flag]));
    let caster = mage(&mut fixture, &[]);
    let living = fixture.spawn_creature(|creature| {
        creature.max_health = 1000;
        creature.health = 1000;
    });
    let ghost = fixture.spawn_creature(|creature| {
        creature.max_health = 1000;
        creature.health = 1000;
        creature.vis_flags = 0x01;
    });

    for spell in [BY_MODE, BY_NEUTRAL_FLAG, BY_ENEMY_FLAG] {
        trigger(&mut fixture, caster, spell, living);
    }
    trigger(&mut fixture, caster, BY_MODE, ghost);

    assert!(
        !has_aura(&mut fixture, living, BY_MODE),
        "a ghost-only spell passes a living unit by"
    );
    assert!(
        has_aura(&mut fixture, ghost, BY_MODE),
        "and lands on a ghost"
    );
    assert!(
        has_aura(&mut fixture, living, BY_NEUTRAL_FLAG),
        "a neutral TARGET_FLAG_UNIT fill skips the ghost test"
    );
    assert!(
        !has_aura(&mut fixture, living, BY_ENEMY_FLAG),
        "an enemy-flag fill does not"
    );
}

/// The dead-target arm of `Spell::CheckTarget`: a player's spell that may not name a corpse passes
/// a dead unit by, while a creature's keeps it unless the target mode is a helpful one.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:7034-7042) over
/// classic/src/game/Spells/SpellMgr.h `IsAllowingDeadTarget` (:260-263)
#[tokio::test]
async fn a_dead_unit_is_passed_by_a_players_spell_and_a_creatures_helpful_one() {
    const HELPFUL: u32 = 900_011;
    const NEUTRAL: u32 = 900_012;
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        marker(HELPFUL, TARGET_UNIT_FRIEND, 0),
        marker(NEUTRAL, TARGET_UNIT, 0),
    ]));
    let player = mage(&mut fixture, &[]);
    let creature = fixture.spawn_creature(|creature| {
        creature.max_health = 1000;
        creature.health = 1000;
    });
    let corpse = |fixture: &mut TestMap| {
        fixture.spawn_creature(|creature| {
            creature.max_health = 1000;
            creature.health = 0;
        })
    };
    let (by_player, by_creature_helpful, by_creature_neutral) = (
        corpse(&mut fixture),
        corpse(&mut fixture),
        corpse(&mut fixture),
    );

    trigger(&mut fixture, player, NEUTRAL, by_player);
    trigger(&mut fixture, creature, HELPFUL, by_creature_helpful);
    trigger(&mut fixture, creature, NEUTRAL, by_creature_neutral);

    assert!(
        !has_aura(&mut fixture, by_player, NEUTRAL),
        "a player's spell passes the dead by"
    );
    assert!(
        !has_aura(&mut fixture, by_creature_helpful, HELPFUL),
        "a creature's helpful spell passes the dead by"
    );
    assert!(
        has_aura(&mut fixture, by_creature_neutral, NEUTRAL),
        "a creature's neutral spell keeps the dead target"
    );
}

/// The game-master arm of `Spell::CheckTarget`: a player hidden with `.gm visible off` is passed by
/// whatever the spell, and a player in GM mode only by a spell that is harmful to him.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6969-6976)
#[tokio::test]
async fn a_gm_hidden_player_is_passed_by_and_a_gm_takes_no_harm() {
    const HELP: u32 = 900_021;
    const HARM: u32 = 900_022;
    let mut fixture = friendly_players(TestMap::new().with_spells([
        marker(HELP, TARGET_UNIT_FRIEND, 0),
        marker(HARM, TARGET_UNIT_ENEMY, 0),
    ]));
    let caster = mage(&mut fixture, &[]);
    if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.race = 1;
    }
    let hidden = fixture.spawn_player(|player| player.race = 1);
    let gm = fixture.spawn_player(|player| player.race = 1);
    fixture.map().sim.gm.invisible.insert(hidden);
    fixture.map().sim.gm.mode.insert(gm);

    trigger(&mut fixture, caster, HELP, hidden);
    trigger(&mut fixture, caster, HELP, gm);
    trigger(&mut fixture, caster, HARM, gm);

    assert!(
        !has_aura(&mut fixture, hidden, HELP),
        "a GM-invisible player is never a target"
    );
    assert!(
        has_aura(&mut fixture, gm, HELP),
        "a GM takes a helpful spell"
    );
    assert!(
        !has_aura(&mut fixture, gm, HARM),
        "a GM is passed by a harmful one"
    );
}

/// The line-of-sight arm of `Spell::CheckTarget` for a unit target that is not the caster: a
/// single-target spell reaching a unit behind a wall passes it by, unless the spell's range is
/// "anywhere"; a chain mode's line of sight is left to the chain.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:7010-7027) over
/// classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpellEffect` (:1421-1437)
#[tokio::test]
async fn a_single_target_spell_passes_a_unit_behind_a_wall_by() {
    // A wall in the x = 3 plane, between the caster at the origin and the target at x = 6.
    const WALL: [[(f32, f32, f32); 3]; 2] = [
        [(3.0, -5.0, -5.0), (3.0, 5.0, -5.0), (3.0, 5.0, 10.0)],
        [(3.0, -5.0, -5.0), (3.0, 5.0, 10.0), (3.0, -5.0, 10.0)],
    ];
    const SIGHTED: u32 = 900_031;
    const ANYWHERE: u32 = 900_032;
    const CHAIN: u32 = 900_033;
    /// `SPELL_RANGE_IDX_ANYWHERE`. upstream: SharedDefines.h (:529).
    const RANGE_ANYWHERE: u32 = 13;
    let mut anywhere = marker(ANYWHERE, TARGET_UNIT_FRIEND, 0);
    anywhere.range_index = RANGE_ANYWHERE;
    let mut fixture = friendly_players(TestMap::new().with_los_occluders(&WALL).with_spells([
        marker(SIGHTED, TARGET_UNIT_FRIEND, 0),
        anywhere,
        marker(CHAIN, TARGET_UNIT_ENEMY, 0),
    ]));
    let caster = mage(&mut fixture, &[]);
    if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.race = 1;
    }
    let sheltered = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 6.0;
    });
    let open = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.y = 6.0;
    });
    // The chain mode is a hostile one, which `CheckCast` holds to a unit the caster may attack: a
    // foe sheltered beside the friend.
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.position.x = 6.0;
        creature.position.y = 1.0;
    });

    for spell in [SIGHTED, ANYWHERE] {
        trigger(&mut fixture, caster, spell, sheltered);
    }
    trigger(&mut fixture, caster, CHAIN, foe);
    trigger(&mut fixture, caster, SIGHTED, open);

    assert!(
        has_aura(&mut fixture, open, SIGHTED),
        "a unit in the open is struck"
    );
    assert!(
        !has_aura(&mut fixture, sheltered, SIGHTED),
        "a unit behind the wall is passed by"
    );
    assert!(
        has_aura(&mut fixture, sheltered, ANYWHERE),
        "an anywhere-range spell ignores the wall"
    );
    assert!(
        has_aura(&mut fixture, foe, CHAIN),
        "a chain mode's line of sight is the chain's"
    );
}

/// The friendly area sweeps gather the caster himself: `SpellNotifierCreatureAndPlayer` skips no
/// one, and `CanAssistSpell` admits the caster — so a friendly area spell lands on its caster too,
/// unless it carries `SPELL_ATTR_EX_EXCLUDE_CASTER`. A hostile sweep never admits him.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`,
/// classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
/// (`TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`, :2417-2420, and the `SPELL_ATTR_EX_EXCLUDE_CASTER`
/// removal, :2693-2696)
#[tokio::test]
async fn a_friendly_area_spell_lands_on_its_caster_unless_it_excludes_him() {
    const FRIENDLY: u32 = 900_041;
    const EXCLUDING: u32 = 900_042;
    const HOSTILE: u32 = 900_043;
    /// `TARGET_LOCATION_CASTER_SRC`, `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`,
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
    const CASTER_SRC: u32 = 22;
    const ENEMY_AT_SRC: u32 = 15;
    const FRIEND_AT_SRC: u32 = 30;
    const RADIUS_INDEX: u32 = 8;
    /// The players' faction template (via their race), so `CanAssistSpell` sees allies.
    const TEMPLATE: u32 = 1;
    let area = |id: u32, mode: u32| {
        let mut area = marker(id, CASTER_SRC, 0);
        area.implicit_target_b = [mode, 0, 0];
        area.radius_index = [RADIUS_INDEX, 0, 0];
        area
    };
    let mut excluding = area(EXCLUDING, FRIEND_AT_SRC);
    excluding.attributes_ex = spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_INDEX, 20.0);
            dbc.push_race(1, 49, 50, TEMPLATE);
            dbc.push_faction_template(TEMPLATE, 10, 0b01, 0b01, 0);
        })
        .with_spells([
            area(FRIENDLY, FRIEND_AT_SRC),
            excluding,
            area(HOSTILE, ENEMY_AT_SRC),
        ]);
    let caster = mage(&mut fixture, &[]);
    let ally = fixture.spawn_player(|player| player.position.x = 2.0);

    for spell in [FRIENDLY, EXCLUDING, HOSTILE] {
        trigger(&mut fixture, caster, spell, caster);
    }

    assert!(
        has_aura(&mut fixture, ally, FRIENDLY) && has_aura(&mut fixture, ally, EXCLUDING),
        "the ally is swept up"
    );
    assert!(
        has_aura(&mut fixture, caster, FRIENDLY),
        "the caster is in his own friendly area"
    );
    assert!(
        !has_aura(&mut fixture, caster, EXCLUDING),
        "SPELL_ATTR_EX_EXCLUDE_CASTER takes him out"
    );
    assert!(
        !has_aura(&mut fixture, caster, HOSTILE),
        "a hostile sweep never admits its caster"
    );
}

/// A script making a player cast is the server's own `Unit::CastSpell(…, TRIGGERED_NONE)`: it never
/// passes the opcode handler, so a spell the player has not learned still casts — announced with
/// `SMSG_SPELL_START` and on the GCD, like any untriggered cast. The port sent every such cast
/// through the `CMSG_CAST_SPELL` path, whose spellbook gate dropped it silently.
///
/// Live: Lady Jaina Proudmoore's gossip has the player cast Jaina's Autograph (23122) on himself
/// (quest 558); no player knows 23122.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` → `Spell::SpellStart`, and
/// classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` (:337-346, the
/// spellbook drop only a client packet meets)
#[tokio::test]
async fn a_scripted_player_cast_needs_no_spellbook_entry() {
    const AUTOGRAPH: u32 = 30_020;
    let mut autograph = self_aura(AUTOGRAPH, 0);
    autograph.start_recovery_time = 1500;
    autograph.start_recovery_category = 133;
    let mut fixture = TestMap::new().with_spells([autograph]);
    let player = mage(&mut fixture, &[]);
    let _ = fixture.drain_packets(player);

    super::ScriptCtx::new(fixture.map(), player).player_cast_spell(player, player, AUTOGRAPH);

    assert!(
        has_aura(&mut fixture, player, AUTOGRAPH),
        "the unlearned spell is cast"
    );
    let opcodes = fixture.sent_opcodes(player);
    assert!(
        opcodes.contains(&wire::SMSG_SPELL_START),
        "an untriggered cast is announced: {opcodes:?}"
    );
    assert!(
        fixture
            .map()
            .sim
            .cooldown_state
            .has_gcd(player, 133, Instant::now()),
        "an untriggered cast starts the GCD"
    );
}

/// A test script whose `OnCheckCast` refuses every cast.
struct RefusesEveryCast;

impl crate::scripts::SpellScript for RefusesEveryCast {
    fn check_cast(
        &self,
        _ctx: &super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), crate::scripts::CastDenied> {
        Err(crate::scripts::CastDenied::BadTargets)
    }
}

/// A test script recording the `strict` of each `OnCheckCast` it is asked.
struct RecordsStrict {
    heard: std::sync::Arc<parking_lot::Mutex<Vec<bool>>>,
}

impl crate::scripts::SpellScript for RecordsStrict {
    fn check_cast(
        &self,
        _ctx: &super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        strict: bool,
    ) -> Result<(), crate::scripts::CastDenied> {
        self.heard.lock().push(strict);
        Ok(())
    }
}

/// A spell's script is asked `OnCheckCast` twice for a cast that goes off: strict when the cast
/// starts, and not strict from `Spell::cast`'s own `CheckCast(false)` — straight after the start
/// for an instant cast, as the bar runs out for a timed one.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` → `PreCastCheck` →
/// `CheckCast(true)`, `Spell::Prepare` (:3083-3084) → `Spell::cast` (:3197-3206, `CheckCast(false)`)
/// → `Spell::OnCheckCast(strict)` (:6002, :7914-7944)
#[tokio::test]
async fn a_scripts_check_cast_is_strict_at_the_start_and_not_as_the_cast_goes_off() {
    const INSTANT: u32 = 30_040;
    const TIMED: u32 = 30_041;
    let aimed = |id: u32, cast_time: u32| {
        let mut buff = self_aura(id, 0);
        buff.casting_time_index = cast_time;
        buff
    };
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorder = || {
        Box::new(RecordsStrict {
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = friendly_players(
        TestMap::new().with_spells([aimed(INSTANT, CAST_INSTANT), aimed(TIMED, CAST_3S)]),
    )
    .with_spell_scripts([(INSTANT, recorder()), (TIMED, recorder())]);
    let caster = mage(&mut fixture, &[INSTANT, TIMED]);

    assert!(cast(&mut fixture, caster, INSTANT, None));
    assert_eq!(
        std::mem::take(&mut *heard.lock()),
        vec![true, false],
        "an instant cast is checked strict, then not as it goes off"
    );

    fixture.map().sim.cooldown_state.gcd_ready.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, TIMED, None));
    assert_eq!(
        *heard.lock(),
        vec![true],
        "a timed cast is checked strict at its start"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        *heard.lock(),
        vec![true, false],
        "and not strict when its bar runs out"
    );
}

/// A creature's cast asks its spell's `OnCheckCast` as a player's does: strict when the cast
/// starts, and not strict from `Spell::cast`'s `CheckCast(false)` — at once for an instant, when
/// the bar runs out for a timed one. A script refusing the strict pass keeps the cast from
/// starting at all; one refusing the non-strict pass stops it as it would go off.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:6002) → `Spell::OnCheckCast`
/// (:7914-7944), asked for every caster from `Spell::SpellStart` (`CheckCast(true)`) and
/// `Spell::cast` (:3197-3206, `CheckCast(false)`)
#[tokio::test]
async fn a_creatures_cast_asks_its_scripts_check_cast_strict_and_not() {
    const INSTANT: u32 = 30_042;
    const TIMED: u32 = 30_043;
    const REFUSED: u32 = 30_044;
    let aimed = |id: u32, cast_time: u32| {
        let mut buff = self_aura(id, 0);
        buff.casting_time_index = cast_time;
        buff
    };
    let heard = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorder = || {
        Box::new(RecordsStrict {
            heard: std::sync::Arc::clone(&heard),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        aimed(INSTANT, CAST_INSTANT),
        aimed(TIMED, CAST_3S),
        aimed(REFUSED, CAST_INSTANT),
    ]))
    .with_spell_scripts([
        (INSTANT, recorder()),
        (TIMED, recorder()),
        (
            REFUSED,
            Box::new(RefusesEveryCast) as Box<dyn crate::scripts::SpellScript>,
        ),
    ]);
    let caster = fixture.spawn_creature(|creature| creature.level = 60);
    let start = Instant::now();

    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, INSTANT, caster, start, false, false),
        Ok(())
    );
    assert_eq!(
        std::mem::take(&mut *heard.lock()),
        vec![true, false],
        "an instant creature cast is checked strict, then not as it goes off"
    );

    fixture.map().sim.cooldown_state.gcd_ready.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, TIMED, caster, start, false, false),
        Ok(())
    );
    assert_eq!(
        *heard.lock(),
        vec![true],
        "a timed creature cast is checked strict at its start"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert_eq!(
        *heard.lock(),
        vec![true, false],
        "and not strict when its bar runs out"
    );

    fixture.map().sim.cooldown_state.gcd_ready.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, REFUSED, caster, start, false, false),
        Err(Reason::BAD_TARGETS),
        "the script's refusal keeps the creature's cast from starting"
    );
    assert!(!has_aura(&mut fixture, caster, REFUSED), "nothing landed");
}

/// Summon Screecher Spirit raises one spirit per creature: its `OnCheckCast` refuses a creature
/// the spell has already hit, and its non-strict pass — the cast going off — is what marks the
/// creature hit. A strict check alone marks nothing; the mark lasts until the creature respawns.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::OnCheckCast` (`case 12699`, :7926-7936),
/// classic/src/game/Entities/Creature.cpp `Creature::RegisterHitBySpell` /
/// `HasBeenHitBySpell` / `ResetSpellHitCounter` (`SetDeathState(JUST_ALIVED)`, :1923)
#[tokio::test]
async fn summon_screecher_spirit_takes_one_spirit_per_creature_life() {
    const SUMMON_SCREECHER_SPIRIT: u32 = 12_699;
    let mut summon = spell(SUMMON_SCREECHER_SPIRIT);
    summon.effect = [EFFECT_DUMMY, 0, 0];
    summon.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    summon.casting_time_index = CAST_INSTANT;
    summon.range_index = RANGE_30;
    let mut fixture = friendly_players(TestMap::new().with_spells([summon.clone()]));
    let caster = mage(&mut fixture, &[SUMMON_SCREECHER_SPIRIT]);
    let screecher = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.position.x = 5.0;
    });
    let other = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.position.y = 5.0;
    });

    assert_eq!(
        fixture
            .map()
            .on_check_cast_refusal(caster, &summon, screecher, true),
        None
    );
    assert_eq!(
        fixture
            .map()
            .on_check_cast_refusal(caster, &summon, caster, true),
        Some(Reason::BAD_TARGETS),
        "only a creature can be the target"
    );
    assert!(
        cast(
            &mut fixture,
            caster,
            SUMMON_SCREECHER_SPIRIT,
            Some(screecher)
        ),
        "the strict check marked nothing: the first spirit is raised"
    );
    fixture.map().sim.cooldown_state.gcd_ready.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(
        !cast(
            &mut fixture,
            caster,
            SUMMON_SCREECHER_SPIRIT,
            Some(screecher)
        ),
        "a creature already hit gives no second spirit"
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get())
    );
    fixture.map().sim.cooldown_state.gcd_ready.clear();
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(
        cast(&mut fixture, caster, SUMMON_SCREECHER_SPIRIT, Some(other)),
        "another creature still gives one"
    );

    fixture.map().respawn_creature(screecher, Instant::now());
    assert_eq!(
        fixture
            .map()
            .on_check_cast_refusal(caster, &summon, screecher, true),
        None,
        "a fresh life has been hit by nothing"
    );
}

/// Capture Spirit can be cast only at the Burning Blade spirits (and the 13019 one): its
/// `OnCheckCast` refuses any other unit target with `SPELL_FAILED_BAD_TARGETS`, on the strict pass
/// a cast starts with as on the non-strict one it goes off with.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::OnCheckCast` (`case 7914`, :7918-7925)
#[tokio::test]
async fn capture_spirit_takes_only_the_listed_spirits() {
    const CAPTURE_SPIRIT: u32 = 7914;
    let mut capture = spell(CAPTURE_SPIRIT);
    capture.effect = [EFFECT_DUMMY, EFFECT_DUMMY, 0];
    capture.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
    capture.casting_time_index = CAST_INSTANT;
    capture.range_index = RANGE_30;
    let mut fixture = friendly_players(TestMap::new().with_spells([capture.clone()]));
    let caster = mage(&mut fixture, &[CAPTURE_SPIRIT]);
    let spirit = fixture.spawn_creature(|creature| {
        creature.entry = 4666;
        creature.faction = FOE_TEMPLATE;
        creature.position.x = 5.0;
    });
    let last_spirit = fixture.spawn_creature(|creature| {
        creature.entry = 13_019;
        creature.faction = FOE_TEMPLATE;
        creature.position.x = 6.0;
    });
    let wolf = fixture.spawn_creature(|creature| {
        creature.entry = 4662;
        creature.faction = FOE_TEMPLATE;
        creature.position.y = 5.0;
    });

    for strict in [true, false] {
        assert_eq!(
            fixture
                .map()
                .on_check_cast_refusal(caster, &capture, spirit, strict),
            None
        );
        assert_eq!(
            fixture
                .map()
                .on_check_cast_refusal(caster, &capture, last_spirit, strict),
            None
        );
        assert_eq!(
            fixture
                .map()
                .on_check_cast_refusal(caster, &capture, wolf, strict),
            Some(Reason::BAD_TARGETS),
            "any other creature is a bad target"
        );
    }
    assert!(
        !cast(&mut fixture, caster, CAPTURE_SPIRIT, Some(wolf)),
        "the cast at another creature is refused"
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get())
    );
    assert!(cast(&mut fixture, caster, CAPTURE_SPIRIT, Some(spirit)));
}

/// A channel-only cast leaves `Spell::CheckCast` the moment its caster-state gates pass: none of
/// the checks after that return runs for it — not the `SPELL_ATTR_EX2_NO_ACTIVE_PETS` refusal, not
/// the spell's own `OnCheckCast` (a script's, or Life Tap's health check). The port ran all three,
/// so a helper with a pet out, or one the spell's script would refuse, never channelled.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5163-5167, the `m_channelOnly`
/// return, ahead of :5962-6002: the trade slot, `NO_ACTIVE_PETS` and `OnCheckCast`)
#[tokio::test]
async fn a_channel_only_cast_skips_every_check_after_check_casts_channel_only_return() {
    /// `SPELL_ATTR_EX2_NO_ACTIVE_PETS`. upstream: SpellDefines.h (:118).
    const SPELL_ATTR_EX2_NO_ACTIVE_PETS: u32 = 0x0001_0000;
    const PETLESS: u32 = 30_030;
    const SCRIPTED: u32 = 30_031;
    /// Life Tap (Rank 1): its health check is `LifeTap::OnCheckCast`.
    const LIFE_TAP: u32 = 1454;
    let channel = |id: u32| {
        let mut ritual = self_aura(id, 0);
        ritual.casting_time_index = CAST_3S;
        ritual.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
        ritual
    };
    let mut petless = channel(PETLESS);
    petless.attributes_ex2 = SPELL_ATTR_EX2_NO_ACTIVE_PETS;
    let mut life_tap = channel(LIFE_TAP);
    life_tap.base_points = [499, 0, 0];
    life_tap.base_dice = [1, 0, 0];
    let mut fixture = TestMap::new()
        .with_spells([petless, channel(SCRIPTED), life_tap])
        .with_spell_scripts([(
            SCRIPTED,
            Box::new(RefusesEveryCast) as Box<dyn crate::scripts::SpellScript>,
        )])
        .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_3S, 3000));
    let pet_owner = mage(&mut fixture, &[]);
    let pet = fixture.spawn_creature(|_| {});
    super::lifecycle_tests::tame(&mut fixture, pet_owner, pet, 60);
    let refused = mage(&mut fixture, &[]);
    let drained = mage(&mut fixture, &[]);
    if let Some(Entity::Player(warlock)) = fixture.map().sim.map.get_mut(drained) {
        warlock.health = 1;
    }

    for (helper, spell) in [
        (pet_owner, PETLESS),
        (refused, SCRIPTED),
        (drained, LIFE_TAP),
    ] {
        fixture.map().cast_channel_only(helper, spell, helper);

        assert!(
            fixture
                .map()
                .sim
                .cast
                .pending
                .get(&helper)
                .is_some_and(|cast| cast.spell == spell && cast.channel_only),
            "the channel-only cast of {spell} runs its bar"
        );
    }
}

/// A charmed player's own cast — the client's `CMSG_CAST_SPELL` — is refused while a charm aura it
/// cannot purge holds it: `SPELL_FAILED_PREVENTED_BY_MECHANIC` naming the charm's mechanic, or
/// `SPELL_FAILED_CHARMED` for a charm that carries none. The server's own cast of the same spell
/// (a script's, the charmed player's AI's) is no client cast and is not refused.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6031-6036,
/// `if (m_clientCast) if (GetCharmer()) if (!CheckSpellCancelsCharm(param1)) result =
/// SPELL_FAILED_CHARMED`, then `param1 ? SPELL_FAILED_PREVENTED_BY_MECHANIC : result`),
/// classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` (:390,
/// `m_clientCast = true`)
#[tokio::test]
async fn a_charmed_players_own_cast_is_refused_and_a_server_cast_is_not() {
    const CHARM: u32 = 785;
    const BARE_CHARM: u32 = 786;
    const SHIELD: u32 = 17;
    /// `MECHANIC_CHARM`.
    const MECHANIC_CHARM: u32 = 1;
    let charm = |id: u32, mechanic: u32| {
        let mut charm = spell(id);
        charm.effect = [EFFECT_APPLY_AURA, 0, 0];
        charm.apply_aura = [auras::AURA_MOD_CHARM, 0, 0];
        charm.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        charm.effect_mechanic = [mechanic, 0, 0];
        charm
    };
    let run = |charm_spell: u32| {
        let mut fixture = dbc_rows(TestMap::new().with_spells([
            charm(CHARM, MECHANIC_CHARM),
            charm(BARE_CHARM, 0),
            self_aura(SHIELD, 0),
        ]));
        let player = mage(&mut fixture, &[SHIELD]);
        let charmer = fixture.spawn_creature(|creature| creature.level = 60);
        let template = fixture
            .map()
            .sim
            .spell_store
            .get(charm_spell)
            .cloned()
            .expect("the charm is in the store");
        aura_state::apply_spell_auras(
            fixture.map(),
            charmer,
            player,
            &template,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            fixture.map().charmer_of(player),
            Some(charmer),
            "the player is under the creature's charm"
        );
        let _ = fixture.drain_packets(player);
        (fixture, player)
    };

    let (mut fixture, player) = run(CHARM);
    assert!(!cast(&mut fixture, player, SHIELD, None));
    let body = last_failure_body(&mut fixture, player).expect("a cast failure");
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::PREVENTED_BY_MECHANIC.get()),
        "the charm's mechanic prevents the cast"
    );
    assert_eq!(
        body.get(REASON_OFFSET + 1..REASON_OFFSET + 5),
        Some(&MECHANIC_CHARM.to_le_bytes()[..]),
        "and the failure names it"
    );
    fixture.map().cast_untriggered(player, SHIELD, player);
    assert!(
        has_aura(&mut fixture, player, SHIELD),
        "the server's own cast is not a client cast and goes through"
    );

    let (mut fixture, player) = run(BARE_CHARM);
    assert!(!cast(&mut fixture, player, SHIELD, None));
    assert_eq!(
        last_failure(&mut fixture, player),
        Some(Reason::CHARMED.get()),
        "a charm without a mechanic refuses with SPELL_FAILED_CHARMED"
    );
}

/// The crowd-control refusals run in upstream's precedence — stunned, silenced, pacified,
/// fleeing, confused — and a refusing aura that carries a mechanic turns the failure into
/// `SPELL_FAILED_PREVENTED_BY_MECHANIC` naming it, whichever state refused.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6083-6099, the
/// `else if` chain, then `param1 ? SPELL_FAILED_PREVENTED_BY_MECHANIC : result`),
/// `Spell::CheckSpellCancelsAuraEffect` (:6100-6121, `param1 = EffectMechanic ?: Mechanic`)
#[tokio::test]
async fn caster_cc_refusals_follow_upstreams_precedence_and_name_the_mechanic() {
    const STUN: u32 = 9_301;
    const SILENCE: u32 = 9_302;
    const PACIFY: u32 = 9_303;
    const FEAR: u32 = 9_304;
    const CONFUSE: u32 = 9_305;
    const MECHANIC_STUN: u32 = 12;
    const MAGIC: u32 = 9_310;
    const PHYSICAL: u32 = 9_311;
    let cc = |id: u32, aura: u32, mechanic: u32| {
        let mut cc = spell(id);
        cc.effect = [EFFECT_APPLY_AURA, 0, 0];
        cc.apply_aura = [aura, 0, 0];
        cc.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        cc.effect_mechanic = [mechanic, 0, 0];
        cc
    };
    let mut magic = self_aura(MAGIC, 0);
    magic.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut physical = self_aura(PHYSICAL, 0);
    physical.prevention_type = spells::SPELL_PREVENTION_TYPE_PACIFY;
    let refusal = |held: &[u32], mechanic: u32, cast_spell: u32| {
        let mut fixture = dbc_rows(TestMap::new().with_spells([
            cc(STUN, auras::AURA_MOD_STUN, mechanic),
            cc(SILENCE, auras::AURA_MOD_SILENCE, 0),
            cc(PACIFY, auras::AURA_MOD_PACIFY, 0),
            cc(FEAR, auras::AURA_MOD_FEAR, 0),
            cc(CONFUSE, auras::AURA_MOD_CONFUSE, 0),
            magic.clone(),
            physical.clone(),
        ]));
        let player = mage(&mut fixture, &[MAGIC, PHYSICAL]);
        let source = fixture.spawn_creature(|creature| creature.level = 60);
        for &id in held {
            let template = fixture
                .map()
                .sim
                .spell_store
                .get(id)
                .cloned()
                .expect("the crowd control is in the store");
            aura_state::apply_spell_auras(
                fixture.map(),
                source,
                player,
                &template,
                0,
                spells::ALL_EFFECTS,
            );
        }
        let _ = fixture.drain_packets(player);
        assert!(!cast(&mut fixture, player, cast_spell, None));
        last_failure_body(&mut fixture, player).expect("a cast failure")
    };

    let body = refusal(&[CONFUSE, SILENCE], 0, MAGIC);
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::SILENCED.get()),
        "silence outranks confusion"
    );
    let body = refusal(&[FEAR, PACIFY], 0, PHYSICAL);
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::PACIFIED.get()),
        "pacify outranks fear"
    );
    let body = refusal(&[CONFUSE, FEAR], 0, MAGIC);
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::FLEEING.get()),
        "fear outranks confusion"
    );
    let body = refusal(&[STUN, SILENCE], MECHANIC_STUN, MAGIC);
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::PREVENTED_BY_MECHANIC.get()),
        "a stun with a mechanic refuses with PREVENTED_BY_MECHANIC"
    );
    assert_eq!(
        body.get(REASON_OFFSET + 1..REASON_OFFSET + 5),
        Some(&MECHANIC_STUN.to_le_bytes()[..]),
        "and the failure names the stun's mechanic"
    );
    let body = refusal(&[STUN], 0, MAGIC);
    assert_eq!(
        body.get(REASON_OFFSET).copied(),
        Some(Reason::STUNNED.get()),
        "a stun without a mechanic refuses with SPELL_FAILED_STUNNED"
    );
}

/// A creature's cast is held to the same `CheckCasterAuras` chain as a player's: the states in
/// upstream's precedence, a refusing aura with a mechanic answering
/// `SPELL_FAILED_PREVENTED_BY_MECHANIC`, a silence or pacify the cast itself purges letting it
/// through (`CheckSpellCancelsSilence` / `CheckSpellCancelsPacify`), and a spell with
/// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS` skipping the chain.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6005-6094),
/// `Spell::CheckSpellCancelsSilence/Pacify` (:6135-6145) → `CheckSpellCancelsAuraEffect`
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture, then one assertion per CheckCasterAuras arm"
)]
async fn creature_caster_aura_refusals_match_check_caster_auras() {
    const STUN: u32 = 9_321;
    const SILENCE: u32 = 9_322;
    const PACIFY: u32 = 9_323;
    const FEAR: u32 = 9_324;
    const CONFUSE: u32 = 9_325;
    const MECHANIC_STUN: u32 = 12;
    const MAGIC: u32 = 9_330;
    const PHYSICAL: u32 = 9_331;
    const MAGIC_PURGING_SILENCE: u32 = 9_332;
    const PHYSICAL_PURGING_PACIFY: u32 = 9_333;
    const UNRESTRICTED: u32 = 9_334;
    /// `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`.
    const IMMUNITY_PURGES_EFFECT: u32 = 0x0000_8000;
    /// `SPELL_AURA_MECHANIC_IMMUNITY`'s sibling, `SPELL_AURA_STATE_IMMUNITY`.
    const AURA_STATE_IMMUNITY: u32 = 38;
    /// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`.
    const IGNORE_CASTER_AND_TARGET_RESTRICTIONS: u32 = 0x1000_0000;
    let cc = |id: u32, aura: u32, mechanic: u32| {
        let mut cc = spell(id);
        cc.effect = [EFFECT_APPLY_AURA, 0, 0];
        cc.apply_aura = [aura, 0, 0];
        cc.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        cc.effect_mechanic = [mechanic, 0, 0];
        cc
    };
    let caster_spell = |id: u32, prevention: u8| {
        let mut cast = self_aura(id, 0);
        cast.prevention_type = prevention;
        cast
    };
    let purging = |id: u32, prevention: u8, purged: u32| {
        let mut cast = caster_spell(id, prevention);
        cast.attributes_ex |= IMMUNITY_PURGES_EFFECT;
        cast.apply_aura = [AURA_STATE_IMMUNITY, 0, 0];
        cast.misc_value = [i32::try_from(purged).expect("an aura type"), 0, 0];
        cast
    };
    let mut unrestricted = caster_spell(UNRESTRICTED, spells::SPELL_PREVENTION_TYPE_SILENCE);
    unrestricted.attributes_ex3 |= IGNORE_CASTER_AND_TARGET_RESTRICTIONS;
    let attempt = |held: &[u32], mechanic: u32, cast_spell: u32| {
        let mut fixture = dbc_rows(TestMap::new().with_spells([
            cc(STUN, auras::AURA_MOD_STUN, mechanic),
            cc(SILENCE, auras::AURA_MOD_SILENCE, 0),
            cc(PACIFY, auras::AURA_MOD_PACIFY, 0),
            cc(FEAR, auras::AURA_MOD_FEAR, 0),
            cc(CONFUSE, auras::AURA_MOD_CONFUSE, 0),
            caster_spell(MAGIC, spells::SPELL_PREVENTION_TYPE_SILENCE),
            caster_spell(PHYSICAL, spells::SPELL_PREVENTION_TYPE_PACIFY),
            purging(
                MAGIC_PURGING_SILENCE,
                spells::SPELL_PREVENTION_TYPE_SILENCE,
                auras::AURA_MOD_SILENCE,
            ),
            purging(
                PHYSICAL_PURGING_PACIFY,
                spells::SPELL_PREVENTION_TYPE_PACIFY,
                auras::AURA_MOD_PACIFY,
            ),
            unrestricted.clone(),
        ]));
        let caster = fixture.spawn_creature(|creature| creature.level = 60);
        let source = fixture.spawn_creature(|creature| creature.level = 60);
        for &id in held {
            let template = fixture
                .map()
                .sim
                .spell_store
                .get(id)
                .cloned()
                .expect("the crowd control is in the store");
            aura_state::apply_spell_auras(
                fixture.map(),
                source,
                caster,
                &template,
                0,
                spells::ALL_EFFECTS,
            );
        }
        let now = Instant::now();
        fixture
            .map()
            .start_creature_cast(caster, cast_spell, caster, now, false, false)
            .err()
    };

    assert_eq!(
        attempt(&[CONFUSE, SILENCE], 0, MAGIC),
        Some(Reason::SILENCED),
        "silence outranks confusion"
    );
    assert_eq!(
        attempt(&[FEAR, PACIFY], 0, PHYSICAL),
        Some(Reason::PACIFIED),
        "pacify outranks fear"
    );
    assert_eq!(
        attempt(&[CONFUSE, FEAR], 0, MAGIC),
        Some(Reason::FLEEING),
        "fear outranks confusion"
    );
    assert_eq!(
        attempt(&[STUN, SILENCE], MECHANIC_STUN, MAGIC),
        Some(Reason::PREVENTED_BY_MECHANIC),
        "a stun with a mechanic refuses with PREVENTED_BY_MECHANIC"
    );
    assert_eq!(
        attempt(&[STUN], 0, MAGIC),
        Some(Reason::STUNNED),
        "a stun without a mechanic refuses with SPELL_FAILED_STUNNED"
    );
    assert_eq!(
        attempt(&[SILENCE], 0, MAGIC_PURGING_SILENCE),
        None,
        "a cast that purges the silence holding its caster goes off"
    );
    assert_eq!(
        attempt(&[PACIFY], 0, PHYSICAL_PURGING_PACIFY),
        None,
        "a cast that purges the pacify holding its caster goes off"
    );
    assert_eq!(
        attempt(&[STUN, SILENCE], 0, UNRESTRICTED),
        None,
        "IGNORE_CASTER_AND_TARGET_RESTRICTIONS skips the caster-aura chain"
    );
}

/// `Spell::CheckCast`'s "check targets" loop at a creature's untriggered cast: a
/// `CastSpell(nullptr, …)` of a spell aimed at a single enemy names no unit and is refused
/// `SPELL_FAILED_BAD_TARGETS` (it does not land on its caster), a friendly single-unit spell is
/// refused at a hostile player, and the enemy spell at that player goes off. A spell whose only
/// target mode is its caster needs no unit.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5046-5094)
#[tokio::test]
async fn a_creatures_cast_needs_a_unit_its_target_modes_admit() {
    const BOLT: u32 = 19_760;
    const MEND: u32 = 19_761;
    const SELF_BUFF: u32 = 19_762;
    let aimed = |id: u32, mode: u32| {
        let mut aimed = spell(id);
        aimed.effect = [EFFECT_DUMMY, 0, 0];
        aimed.implicit_target_a = [mode, 0, 0];
        aimed.casting_time_index = CAST_INSTANT;
        aimed.range_index = RANGE_30;
        aimed
    };
    let mut fixture = friendly_players(TestMap::new().with_spells([
        aimed(BOLT, TARGET_UNIT_ENEMY),
        aimed(MEND, TARGET_UNIT_FRIEND),
        aimed(SELF_BUFF, TARGET_UNIT_CASTER),
    ]));
    let caster = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });
    let player = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 5.0;
    });
    let now = Instant::now();
    let untargeted = |fixture: &mut TestMap, id: u32| {
        cast_state::mark_next_cast_untargeted(fixture.map());
        fixture
            .map()
            .start_creature_cast(caster, id, caster, now, false, false)
            .err()
    };

    assert_eq!(
        untargeted(&mut fixture, BOLT),
        Some(Reason::BAD_TARGETS),
        "a single-enemy spell naming no unit is refused, not cast at its caster"
    );
    assert_eq!(
        untargeted(&mut fixture, SELF_BUFF),
        None,
        "a spell aimed at its own caster needs no named unit"
    );
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, MEND, player, now, false, false)
            .err(),
        Some(Reason::BAD_TARGETS),
        "a friendly spell is refused at a hostile player"
    );
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, BOLT, player, now, false, false)
            .err(),
        None,
        "the enemy spell at the hostile player goes off"
    );
}

/// A script's `CastSpell(target, spell, TRIGGERED_IGNORE_GCD | TRIGGERED_IGNORE_CURRENT_CASTED_SPELL |
/// TRIGGERED_IGNORE_COSTS | …)` without `TRIGGERED_OLD_TRIGGERED` is an untriggered cast: it is
/// announced with `SMSG_SPELL_START`, while each flag waives one gate — a running global cooldown,
/// the cast on the bar (which keeps running) and the mana the caster lacks. The same cast with no
/// flag is refused.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:466-469, `m_ignoreGCD`,
/// `m_ignoreCosts`, `m_ignoreConcurrentCasts`), `Spell::CheckCast` (:4689, :5151),
/// `Spell::Prepare` (:3069-3079)
#[tokio::test]
async fn a_partial_trigger_flag_cast_is_untriggered_but_waives_its_flagged_gates() {
    use crate::spells::partial_trigger_flag as flag;
    const BOLT: u32 = 90_150;
    const STRIKE: u32 = 90_151;
    let mut strike = nuke(STRIKE);
    strike.casting_time_index = CAST_INSTANT;
    strike.start_recovery_category = 133;
    strike.start_recovery_time = 1500;
    let mut fixture = friendly_players(TestMap::new().with_spells([nuke(BOLT), strike]));
    let mage = mage(&mut fixture, &[BOLT]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.max_health = 100_000;
        creature.health = 100_000;
        creature.position.x = 10.0;
    });
    // The bolt on its bar, the global cooldown running, the mana spent.
    assert!(cast_state::begin_cast(
        fixture.map(),
        mage,
        BOLT,
        Some(foe),
        None,
        None,
        None
    ));
    let now = Instant::now();
    fixture.map().sim.cooldown_state.add_gcd_category(
        mage,
        133,
        now + Duration::from_secs(10),
        now,
    );
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.power = 0;
    }
    let _ = fixture.drain_packets(mage);
    let health = |fixture: &mut TestMap| fixture.map().sim.map.get(foe).map_or(0, Entity::health);

    super::ScriptCtx::new(fixture.map(), mage).cast_with_partial_trigger_flags(
        mage,
        Some(foe),
        STRIKE,
        0,
    );
    assert_eq!(
        health(&mut fixture),
        100_000,
        "unflagged, the strike is refused"
    );

    let started = super::ScriptCtx::new(fixture.map(), mage).cast_with_partial_trigger_flags(
        mage,
        Some(foe),
        STRIKE,
        flag::IGNORE_GCD
            | flag::IGNORE_CURRENT_CASTED_SPELL
            | flag::IGNORE_COSTS
            | flag::IGNORE_HIT_CALCULATION,
    );

    assert!(started, "the flagged strike starts");
    assert!(health(&mut fixture) < 100_000, "and lands, never missing");
    assert!(
        saw_spell_start(&mut fixture, mage, STRIKE),
        "an untriggered cast is announced"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&mage)
            .map(|cast| cast.spell),
        Some(BOLT),
        "the bolt keeps its bar"
    );
    assert_eq!(mana(&mut fixture, mage), 0, "no mana is asked for or taken");
}

/// A script's partial-trigger-flag cast can name the spell it is cast from
/// (`Unit::CastSpell(args, spellInfo, flags, nullptr, nullptr, ObjectGuid(), triggeredBy)`):
/// the new cast's `m_triggeredBySpellInfo` is that spell, which the auras it applies record —
/// whether it lands at once or when its cast bar runs out. Gothik's Shadow Bolt recast passes its
/// own spell this way.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell(SpellCastArgs&, …)` (:1469-1495,
/// `triggeredBy`) → classic/src/game/Spells/Spell.cpp `Spell::Spell` (:396,
/// `m_triggeredBySpellInfo = triggeredBy`) and `Spell::DoSpellHitOnUnit` (:1445,
/// `CreateSpellAuraHolder(…, m_triggeredBySpellInfo)`); `boss_gothik.cpp`
/// `ShadowboltGothik::OnEffectExecute` (:531)
#[tokio::test]
async fn a_partial_trigger_flag_cast_carries_the_spell_it_was_cast_from() {
    use crate::spells::partial_trigger_flag as flag;
    const SLOW_HEX: u32 = 90_160;
    const QUICK_HEX: u32 = 90_161;
    const PARENT: u32 = 90_162;
    let hex = |id: u32, cast_time: u32| {
        let mut hex = spell(id);
        hex.effect = [EFFECT_APPLY_AURA, 0, 0];
        hex.apply_aura = [AURA_DUMMY, 0, 0];
        hex.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        hex.casting_time_index = cast_time;
        hex.range_index = RANGE_30;
        hex
    };
    let mut fixture = friendly_players(TestMap::new().with_spells([
        hex(SLOW_HEX, CAST_3S),
        hex(QUICK_HEX, CAST_INSTANT),
        spell(PARENT),
    ]));
    let mage = mage(&mut fixture, &[]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.position.x = 10.0;
    });
    let parent_of = |fixture: &mut TestMap, hex: u32| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .find(|aura| aura.spell == hex)
            .map(|aura| aura.triggered_by)
    };

    // An instant cast lands at once.
    let started = super::ScriptCtx::new(fixture.map(), mage)
        .cast_with_partial_trigger_flags_and_script_value(
            mage,
            Some(foe),
            QUICK_HEX,
            flag::IGNORE_GCD | flag::IGNORE_HIT_CALCULATION,
            1,
            Some(PARENT),
        );
    assert!(started);
    assert_eq!(
        parent_of(&mut fixture, QUICK_HEX),
        Some(Some(PARENT)),
        "the instant hex records the spell it was cast from"
    );

    // A timed cast carries it through its bar.
    let now = Instant::now();
    let started = super::ScriptCtx::new(fixture.map(), mage)
        .cast_with_partial_trigger_flags_and_script_value(
            mage,
            Some(foe),
            SLOW_HEX,
            flag::IGNORE_GCD | flag::IGNORE_HIT_CALCULATION,
            1,
            Some(PARENT),
        );
    assert!(started);
    assert_eq!(parent_of(&mut fixture, SLOW_HEX), None, "still on its bar");
    complete(&mut fixture, now + Duration::from_secs(4));
    assert_eq!(
        parent_of(&mut fixture, SLOW_HEX),
        Some(Some(PARENT)),
        "the timed hex records it when its bar runs out"
    );
}

/// A creature's untriggered cast runs `CheckCast`'s global-cooldown gate and `Prepare` stamps the
/// cooldown, exactly as a player's does: a second spell of the same `StartRecoveryCategory` is
/// refused `SPELL_FAILED_NOT_READY` while the first one's `StartRecoveryTime` runs — the creature's
/// own, unmodded `WorldObject::AddGCD` duration — a spell outside that category is not, and a
/// script's `TRIGGERED_IGNORE_GCD` waives the gate.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4689, `HasGCD`),
/// `Spell::Prepare` (:3076, `AddGCD`); classic/src/game/Entities/Object.cpp
/// `WorldObject::AddGCD` (:2599-2606)
#[tokio::test]
async fn a_creatures_untriggered_cast_checks_and_starts_its_global_cooldown() {
    use crate::spells::partial_trigger_flag as flag;
    const STRIKE: u32 = 90_160;
    const SLAM: u32 = 90_161;
    const OFF_GCD: u32 = 90_162;
    let instant = |id: u32, category: u32, time: u32| {
        let mut strike = nuke(id);
        strike.casting_time_index = CAST_INSTANT;
        strike.mana_cost = 0;
        strike.start_recovery_category = category;
        strike.start_recovery_time = time;
        strike
    };
    let mut fixture = friendly_players(TestMap::new().with_spells([
        instant(STRIKE, 133, 1500),
        instant(SLAM, 133, 1500),
        instant(OFF_GCD, 0, 0),
    ]));
    let caster = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.health = 5000;
        player.max_health = 5000;
        player.position.x = 10.0;
    });
    let now = Instant::now();

    fixture
        .map()
        .start_creature_cast(caster, STRIKE, victim, now, false, false)
        .expect("the first strike goes off");
    let cooldowns = &fixture.map().sim.cooldown_state;
    assert!(
        cooldowns.has_gcd(caster, 133, now + Duration::from_millis(1499)),
        "the strike stamps its category's global cooldown"
    );
    assert!(
        !cooldowns.has_gcd(caster, 133, now + Duration::from_millis(1500)),
        "for the spell's own StartRecoveryTime"
    );
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, SLAM, victim, now, false, false),
        Err(Reason::NOT_READY),
        "a spell of the same category waits out the global cooldown"
    );
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, OFF_GCD, victim, now, false, false),
        Ok(()),
        "a spell outside the category is not held"
    );
    assert!(
        super::ScriptCtx::new(fixture.map(), caster).cast_with_partial_trigger_flags(
            caster,
            Some(victim),
            SLAM,
            flag::IGNORE_GCD,
        ),
        "TRIGGERED_IGNORE_GCD waives the gate"
    );
}

/// An instant, costless creature nuke for the `IsSpellReady` tests.
fn instant_strike(id: u32) -> SpellTemplate {
    let mut strike = nuke(id);
    strike.casting_time_index = CAST_INSTANT;
    strike.mana_cost = 0;
    strike
}

/// A hostile level-60 creature and a sturdy player victim `x` yards from it.
fn creature_and_victim(fixture: &mut TestMap, x: f32) -> (ObjectGuid, ObjectGuid) {
    let caster = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.health = 50_000;
        player.max_health = 50_000;
        player.position.x = x;
    });
    (caster, victim)
}

/// A creature's untriggered cast runs `CheckCast`'s first gate, `IsSpellReady`, as a player's
/// does: the spell's own recovery and its category's shared recovery, both stamped by the cast
/// that went off (`SendSpellCooldown` → `WorldObject::AddCooldown`), refuse a recast
/// `SPELL_FAILED_NOT_READY` until they lapse, unless the cast carries `TRIGGERED_IGNORE_COOLDOWNS`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4677-4686, `IsSpellReady`),
/// `Spell::SendSpellCooldown` (:3510-3517); classic/src/game/Entities/Object.cpp
/// `WorldObject::AddCooldown`, `WorldObject::IsSpellReady` (:2702-2746)
#[tokio::test]
async fn a_creatures_untriggered_cast_waits_out_its_spell_and_category_cooldowns() {
    const CLEAVE: u32 = 90_170;
    const SUNDER: u32 = 90_171;
    let mut cleave = instant_strike(CLEAVE);
    cleave.recovery_time = 10_000;
    cleave.category = 77;
    cleave.category_recovery_ms = 4_000;
    let mut sunder = instant_strike(SUNDER);
    sunder.category = 77;
    let mut fixture = friendly_players(TestMap::new().with_spells([cleave, sunder]));
    let (caster, victim) = creature_and_victim(&mut fixture, 3.0);
    let now = Instant::now();
    let mut cast_at = |spell: u32, after_ms: u64| {
        fixture.map().start_creature_cast(
            caster,
            spell,
            victim,
            now + Duration::from_millis(after_ms),
            false,
            false,
        )
    };

    cast_at(CLEAVE, 0).expect("the first cleave goes off");
    assert_eq!(
        cast_at(CLEAVE, 0),
        Err(Reason::NOT_READY),
        "the cleave waits out its own recovery"
    );
    assert_eq!(
        cast_at(SUNDER, 0),
        Err(Reason::NOT_READY),
        "a spell of the cleave's category waits out the shared recovery"
    );
    // The cooldown is stamped at the real clock a hair after `now`; a little slack past each
    // recovery keeps the lapse unambiguous.
    assert_eq!(cast_at(SUNDER, 4_100), Ok(()), "and casts once it lapses");
    assert_eq!(
        cast_at(CLEAVE, 10_100),
        Ok(()),
        "the cleave recasts once its own recovery lapses"
    );
    assert!(
        super::ScriptCtx::new(fixture.map(), caster).cast_with_partial_trigger_flags(
            caster,
            Some(victim),
            CLEAVE,
            crate::spells::partial_trigger_flag::IGNORE_COOLDOWNS,
        ),
        "TRIGGERED_IGNORE_COOLDOWNS waives the gate"
    );
}

/// `IsSpellReady` ignores a passive spell ("client side visual only"), and its school-lockout arm
/// is part of `CheckCast`'s first gate: a locked-out silence spell is refused
/// `SPELL_FAILED_NOT_READY` before any target check — even at a target out of its range.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4677-4686);
/// classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady` (:2741-2742, `CheckLockout`)
#[tokio::test]
async fn a_creatures_locked_out_school_refuses_before_its_target_checks() {
    const BOLT: u32 = 90_172;
    const PASSIVE: u32 = 90_173;
    let mut bolt = instant_strike(BOLT);
    bolt.prevention_type = crate::spells::SPELL_PREVENTION_TYPE_SILENCE;
    bolt.school = 4;
    let mut passive = instant_strike(PASSIVE);
    passive.attributes |= 0x40; // SPELL_ATTR_PASSIVE
    let mut fixture = friendly_players(TestMap::new().with_spells([bolt, passive]));
    let (caster, victim) = creature_and_victim(&mut fixture, 3.0);
    let far = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 80.0;
    });
    let now = Instant::now();

    fixture
        .map()
        .sim
        .cooldown_state
        .spell
        .insert((caster, PASSIVE), now + Duration::from_secs(60));
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, PASSIVE, victim, now, false, false),
        Ok(()),
        "a passive spell is never held by IsSpellReady"
    );

    fixture
        .map()
        .sim
        .school_lockout
        .insert((caster, 4), now + Duration::from_secs(5));
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, BOLT, far, now, false, false),
        Err(Reason::NOT_READY),
        "a locked-out school refuses its silence spell before the range check"
    );
}

/// Whether `observer` was sent an `SMSG_SPELL_START` for `spell`.
fn saw_spell_start(fixture: &mut TestMap, observer: ObjectGuid, spell: u32) -> bool {
    fixture.drain_packets(observer).iter().any(|packet| {
        matches!(packet, Outgoing::Packet { opcode, body }
            if *opcode == wire::opcodes::SMSG_SPELL_START
                && body.windows(4).any(|word| word == spell.to_le_bytes()))
    })
}

/// A script's foreign `Unit::CastSpell(target, spell, TRIGGERED_NONE)` is a full untriggered cast
/// for a creature caster too: announced with `SMSG_SPELL_START` and held on its cast bar for its
/// cast time, not landed on the spot.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` → classic/src/game/Spells/
/// Spell.cpp `Spell::SpellStart` → `Spell::Prepare` (:2969-2982, `SendSpellStart`; the cast timer)
#[tokio::test]
async fn a_scripts_foreign_creature_cast_runs_the_cast_bar() {
    const BOLT: u32 = 9_101;
    let mut bolt = nuke(BOLT);
    bolt.mana_cost = 0;
    let mut fixture = friendly_players(TestMap::new().with_spells([bolt]));
    let watcher = mage(&mut fixture, &[]);
    // A hostile caster, so the bolt's enemy mode admits its victim (`CheckCast`'s "check targets").
    let caster = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = FOE_TEMPLATE;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 10.0;
    });
    let _ = fixture.drain_packets(watcher);

    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: caster,
    };
    ctx.creature_cast(caster, victim, BOLT);

    assert!(
        saw_spell_start(&mut fixture, watcher, BOLT),
        "the creature's cast is announced"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell),
        Some(BOLT),
        "and held on its 3-second cast bar"
    );
}

/// A script's raw `Unit::CastSpell(target, spell, TRIGGERED_NONE)` from a creature that is
/// already casting is no `DoCastSpellIfCan`: nothing refuses it as "already casting", and once it
/// passes its checks `SetCurrentCastedSpell` interrupts the running cast and puts the new one on
/// the cast bar. An AI cast (`DoCastSpellIfCan`) still waits its turn.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3072) →
/// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4217-4227,
/// `InterruptSpell(CSpellType, false)`); classic/src/game/AI/BaseAI/UnitAI.cpp
/// `UnitAI::DoCastSpellIfCan` (`CAST_FAIL_IS_CASTING`, :280)
#[tokio::test]
async fn a_scripts_raw_creature_cast_interrupts_the_cast_in_progress() {
    const BOLT: u32 = 9_103;
    const SHADOW_BOLT: u32 = 9_104;
    let mut bolt = nuke(BOLT);
    bolt.mana_cost = 0;
    let mut shadow_bolt = nuke(SHADOW_BOLT);
    shadow_bolt.mana_cost = 0;
    let mut fixture = friendly_players(TestMap::new().with_spells([bolt, shadow_bolt]));
    let caster = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = FOE_TEMPLATE;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 10.0;
    });
    let now = Instant::now();
    let pending = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell)
    };
    fixture
        .map()
        .start_creature_cast(caster, BOLT, victim, now, false, false)
        .expect("the first bolt starts");
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, SHADOW_BOLT, victim, now, false, false),
        Err(Reason::SPELL_IN_PROGRESS),
        "an AI cast waits for the one in progress"
    );
    assert_eq!(pending(&mut fixture), Some(BOLT));

    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: caster,
    };
    ctx.creature_cast(caster, victim, SHADOW_BOLT);

    assert_eq!(
        pending(&mut fixture),
        Some(SHADOW_BOLT),
        "the raw cast interrupted the bolt and took the cast bar"
    );
}

/// `.cast <spell>` is the GM's own `CastSpell(target, spell, TRIGGERED_NONE)` — announced and held
/// on the cast bar — and `.cast <spell> triggered` is `TRIGGERED_OLD_TRIGGERED`, landed at once.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleCastCommand` (:5838-5845)
#[tokio::test]
async fn the_gm_cast_command_is_untriggered_unless_told_triggered() {
    const BOLT: u32 = 9_102;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(BOLT)]));
    let gm = mage(&mut fixture, &[]);
    let victim = fixture.spawn_creature(|creature| creature.position.x = 10.0);
    fixture.map().sim.selections.insert(gm, victim);
    let _ = fixture.drain_packets(gm);

    fixture.map().run_gm_command(
        gm,
        crate::commands::GmCommand::Cast {
            spell: BOLT,
            triggered: false,
        },
    );
    assert!(saw_spell_start(&mut fixture, gm, BOLT), "announced");
    assert!(
        fixture.map().sim.cast.pending.contains_key(&gm),
        "and held on the cast bar"
    );

    fixture.map().interrupt_cast(gm);
    let health = fixture.map().sim.map.get(victim).map_or(0, Entity::health);
    fixture.map().run_gm_command(
        gm,
        crate::commands::GmCommand::Cast {
            spell: BOLT,
            triggered: true,
        },
    );
    assert!(
        fixture.map().sim.map.get(victim).map_or(0, Entity::health) < health,
        "the triggered cast lands at once"
    );
}

/// A meeting stone's summon is the user's untriggered cast AT THEMSELVES: announced, and not
/// refused for the summoned player being out of the spell's range — that player is read off the
/// user's selection when the portal opens.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
/// (`GAMEOBJECT_TYPE_MEETINGSTONE`, :1925-1953; `new Spell(user, 23598, 0)` with
/// `targets.setUnitTarget(user)`, :2026-2032)
#[tokio::test]
async fn a_meeting_stone_summon_is_the_users_untriggered_cast_at_themselves() {
    const MEETINGSTONE_SUMMON: u32 = 23_598;
    let mut ritual = spell(MEETINGSTONE_SUMMON);
    ritual.effect = [EFFECT_DUMMY, 0, 0];
    ritual.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    ritual.range_index = RANGE_30;
    let mut fixture = dbc_rows(TestMap::new().with_spells([ritual]));
    let user = mage(&mut fixture, &[]);
    let far_mate = fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 500.0;
    });
    fixture.map().sim.group_rosters.insert(user, vec![far_mate]);
    fixture.map().sim.group_rosters.insert(far_mate, vec![user]);
    fixture.map().sim.selections.insert(user, far_mate);
    let stone = fixture.spawn_gameobject(|object| {
        object.go_type = crate::entities::go_type::MEETINGSTONE;
        object.data[0] = 1;
        object.data[1] = 60;
    });
    let _ = fixture.drain_packets(user);

    fixture.map().use_meetingstone(user, stone);

    assert!(
        saw_spell_start(&mut fixture, user, MEETINGSTONE_SUMMON),
        "the summon is an announced, untriggered cast"
    );
}

/// Stratholme's timed-event reward casts its spell on every player as upstream's TRIGGERED
/// self-cast: no `SMSG_CAST_RESULT` reaches the player, as for any triggered cast.
///
/// upstream: `stratholme/stratholme.cpp`
/// (:381, `sourcePlayer->CastSpell(sourcePlayer, SPELL_YSIDA_FREED, TRIGGERED_OLD_TRIGGERED)`) and
/// `stratholmeScripts.cpp` (:80-86, `SPELL_BARON_ULTIMATUM`, `TRIGGERED_OLD_TRIGGERED`)
#[tokio::test]
async fn the_map_players_reward_cast_is_triggered() {
    const REWARD: u32 = 9_103;
    let mut fixture = TestMap::new().with_spells([self_aura(REWARD, 0)]);
    let player = mage(&mut fixture, &[]);
    let _ = fixture.drain_packets(player);

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::RewardMapPlayers {
            remove_aura: 0,
            kill_credit_npc: 0,
            cast_spell: REWARD,
        }]);

    assert!(has_aura(&mut fixture, player, REWARD), "the reward lands");
    assert!(
        !fixture.drain_packets(player).iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, .. } if *opcode == crate::update::SMSG_CAST_RESULT
        )),
        "a triggered cast reports no cast result"
    );
}

/// `SPELL_AURA_MOD_STAT` — a stamina buff, positive.
const AURA_MOD_STAT: u32 = 29;
/// `STAT_STAMINA` (`EffectMiscValue` of a stamina buff).
const STAT_STAMINA: i32 = 2;
/// `SPELLFAMILY_PRIEST`.
const FAMILY_PRIEST: u32 = 6;
/// `SPELL_FAILED_AURA_BOUNCED`.
const AURA_BOUNCED: u8 = 0x07;
/// `SPELL_FAILED_NOTHING_TO_DISPEL`.
const NOTHING_TO_DISPEL: u8 = 0x4E;

/// A Power Word: Fortitude-shaped instant friendly stamina buff worth `points + 1`.
fn fortitude(id: u32, points: i32) -> SpellTemplate {
    let mut buff = spell(id);
    buff.effect = [EFFECT_APPLY_AURA, 0, 0];
    buff.apply_aura = [AURA_MOD_STAT, 0, 0];
    buff.misc_value = [STAT_STAMINA, 0, 0];
    buff.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    buff.base_points = [points, 0, 0];
    buff.base_dice = [1, 0, 0];
    buff.family_name = FAMILY_PRIEST;
    buff.family_flags = 0x8;
    buff.casting_time_index = CAST_INSTANT;
    buff.range_index = RANGE_30;
    buff
}

/// A priest, a fellow player and a second priest, all of one friendly race, `spells` in the store
/// and known to the first priest.
fn three_friends(spells: &[SpellTemplate]) -> (TestMap, ObjectGuid, ObjectGuid, ObjectGuid) {
    let mut fixture = friendly_players(TestMap::new().with_spells(spells.to_vec()));
    let known: Vec<u32> = spells.iter().map(|spell| spell.id).collect();
    let priest = mage(&mut fixture, &known);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(priest) {
        player.race = 1;
    }
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 5.0;
    });
    let other = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.y = 5.0;
    });
    (fixture, priest, friend, other)
}

/// "Check if more powerful spell applied on target": a player's buff that cannot stack with a
/// HIGHER RANK of itself the target already wears is refused `SPELL_FAILED_AURA_BOUNCED` before it
/// commits, and the rank on the target stays.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-4994, the
/// `IsSpellHigherRankOfSpell` arm)
#[tokio::test]
async fn a_lower_rank_buff_bounces_off_a_higher_rank_on_the_target() {
    const RANK_1: u32 = 1_243;
    const RANK_2: u32 = 1_244;
    let (mut fixture, priest, friend, other) =
        three_friends(&[fortitude(RANK_1, 2), fortitude(RANK_2, 7)]);
    let mut store =
        spells::SpellStore::from_templates([fortitude(RANK_1, 2), fortitude(RANK_2, 7)]);
    store.augment_chains([(RANK_1, RANK_2)].into_iter());
    fixture.map().sim.spell_store = std::sync::Arc::new(store);
    // Another priest's rank 2 is on the friend.
    trigger(&mut fixture, other, RANK_2, friend);
    assert!(has_aura(&mut fixture, friend, RANK_2), "rank 2 holds");
    let _ = fixture.drain_packets(priest);

    assert!(!begin_cast(
        fixture.map(),
        priest,
        RANK_1,
        Some(friend),
        None,
        None,
        None
    ));
    assert_eq!(last_failure(&mut fixture, priest), Some(AURA_BOUNCED));
    assert!(
        !has_aura(&mut fixture, friend, RANK_1),
        "rank 1 never landed"
    );
    assert!(has_aura(&mut fixture, friend, RANK_2), "rank 2 stays");
}

/// The strength half of the same arm: a buff the target already wears from ANOTHER caster, and
/// cannot stack, refuses an incoming cast whose maximum value is weaker — and lets through one
/// that is at least as strong.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-4994) over
/// classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger` (:1602-1638)
#[tokio::test]
async fn a_weaker_buff_bounces_off_a_similar_stronger_one() {
    const FORTITUDE: u32 = 1_245;
    let (mut fixture, priest, friend, other) = three_friends(&[fortitude(FORTITUDE, 9)]);
    // The other priest's copy is worth 30, the first priest's at most 10.
    fixture
        .map()
        .sim
        .pending_custom_base_points
        .insert((other, FORTITUDE), [Some(30), None, None]);
    trigger(&mut fixture, other, FORTITUDE, friend);
    fixture
        .map()
        .sim
        .pending_custom_base_points
        .remove(&(other, FORTITUDE));
    assert!(
        has_aura(&mut fixture, friend, FORTITUDE),
        "the strong copy holds"
    );
    let _ = fixture.drain_packets(priest);

    assert!(!begin_cast(
        fixture.map(),
        priest,
        FORTITUDE,
        Some(friend),
        None,
        None,
        None
    ));
    assert_eq!(last_failure(&mut fixture, priest), Some(AURA_BOUNCED));

    // A weaker copy from the other priest lets the first priest's cast through.
    let (mut fixture, priest, friend, other) = three_friends(&[fortitude(FORTITUDE, 9)]);
    fixture
        .map()
        .sim
        .pending_custom_base_points
        .insert((other, FORTITUDE), [Some(5), None, None]);
    trigger(&mut fixture, other, FORTITUDE, friend);
    fixture
        .map()
        .sim
        .pending_custom_base_points
        .remove(&(other, FORTITUDE));
    let _ = fixture.drain_packets(priest);
    let started = begin_cast(
        fixture.map(),
        priest,
        FORTITUDE,
        Some(friend),
        None,
        None,
        None,
    );
    assert_eq!(last_failure(&mut fixture, priest), None);
    assert!(started, "the stronger cast goes on");
}

/// The classic effect-0 dispel arm: a spell whose only effect is a dispel needs an aura of its
/// dispel type on the target, or the player is told `SPELL_FAILED_NOTHING_TO_DISPEL`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4996-5027)
#[tokio::test]
async fn a_lone_dispel_with_nothing_to_dispel_is_refused() {
    /// `SPELL_EFFECT_DISPEL`.
    const EFFECT_DISPEL: i32 = 38;
    /// `DISPEL_MAGIC`.
    const DISPEL_MAGIC: i32 = 1;
    const DISPEL: u32 = 527;
    let mut dispel = spell(DISPEL);
    dispel.effect = [EFFECT_DISPEL, 0, 0];
    dispel.misc_value = [DISPEL_MAGIC, 0, 0];
    dispel.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    dispel.casting_time_index = CAST_INSTANT;
    dispel.range_index = RANGE_30;
    let (mut fixture, priest, friend, _) = three_friends(&[dispel]);
    let _ = fixture.drain_packets(priest);

    assert!(!begin_cast(
        fixture.map(),
        priest,
        DISPEL,
        Some(friend),
        None,
        None,
        None
    ));
    assert_eq!(last_failure(&mut fixture, priest), Some(NOTHING_TO_DISPEL));
}

/// A triggered cast still runs `CheckCast(true)`'s unit-target arms and its effect-mode check
/// (`SpellStart` → `PreCastCheck`): a friendly spell at an untargetable friend, a hostile spell at
/// a friend, and a beast-only spell at a player are each refused before anything lands, and the
/// player caster hears why.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3011-3016) →
/// `Spell::CheckCast` (:4910-4922 the untargetable and creature-type arms, :5046-5094 the
/// effect-mode arm)
#[tokio::test]
async fn a_triggered_cast_still_runs_checkcasts_target_arms() {
    const HELP: u32 = 900_061;
    const HARM: u32 = 900_062;
    const BEASTS_ONLY: u32 = 900_063;
    /// `UNIT_FLAG_UNTARGETABLE`.
    const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
    /// `CREATURE_TYPE_BEAST`'s bit.
    const BEAST_MASK: u32 = 1;
    let mut beasts = marker(BEASTS_ONLY, TARGET_UNIT_FRIEND, 0);
    beasts.target_creature_type = BEAST_MASK;
    let mut fixture = friendly_players(TestMap::new().with_spells([
        marker(HELP, TARGET_UNIT_FRIEND, 0),
        marker(HARM, TARGET_UNIT_ENEMY, 0),
        beasts,
    ]));
    let caster = mage(&mut fixture, &[]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.race = 1;
    }
    let hidden = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 5.0;
        player.unit_flags |= UNIT_FLAG_UNTARGETABLE;
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.y = 5.0;
    });
    let _ = fixture.drain_packets(caster);

    trigger(&mut fixture, caster, HELP, hidden);
    assert!(!has_aura(&mut fixture, hidden, HELP), "untargetable");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get())
    );

    trigger(&mut fixture, caster, HARM, friend);
    assert!(!has_aura(&mut fixture, friend, HARM), "not attackable");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get())
    );

    trigger(&mut fixture, caster, BEASTS_ONLY, friend);
    assert!(!has_aura(&mut fixture, friend, BEASTS_ONLY), "not a beast");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::TARGET_IS_PLAYER.get())
    );

    // The control: the same friendly spell at a targetable friend lands.
    trigger(&mut fixture, caster, HELP, friend);
    assert!(has_aura(&mut fixture, friend, HELP));
}

/// The location rows still hold a triggered cast — answered `SPELL_FAILED_DONT_REPORT`, not the
/// reason an untriggered cast hears: a battleground-only spell triggered outside one lands
/// nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5096-5107)
#[tokio::test]
async fn a_triggered_cast_outside_its_location_is_refused_unreported() {
    const BG_ONLY: u32 = 900_064;
    /// `SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS`.
    const ONLY_BATTLEGROUNDS: u32 = 0x0000_0800;
    let mut bg_only = self_aura(BG_ONLY, 0);
    bg_only.attributes_ex3 |= ONLY_BATTLEGROUNDS;
    let mut fixture = TestMap::new().with_spells([bg_only]);
    let player = mage(&mut fixture, &[]);
    let _ = fixture.drain_packets(player);

    trigger(&mut fixture, player, BG_ONLY, player);

    assert!(!has_aura(&mut fixture, player, BG_ONLY));
    assert_eq!(
        last_failure(&mut fixture, player),
        Some(Reason::DONT_REPORT.get())
    );
}

/// A 5-yard `SpellRadius.dbc` row.
const RADIUS_5: u32 = 8;
/// An 8-to-30-yard `SpellRange.dbc` row.
const RANGE_8_30: u32 = 34;

/// A 3-second, 30-yard, 100-mana area nuke whose effect sweeps the enemies within five yards of the
/// cast's `mode` point, carrying the location flag `targets` (Flamestrike for the destination).
fn ground_nuke(id: u32, mode: u32, targets: u32) -> SpellTemplate {
    let mut ground = nuke(id);
    ground.implicit_target_a = [mode, 0, 0];
    ground.radius_index = [RADIUS_5, 0, 0];
    ground.targets = targets;
    ground.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    ground
}

/// A `CMSG_CAST_SPELL` naming only a point: the destination under `TARGET_FLAG_DEST_LOCATION`,
/// or the source under `TARGET_FLAG_SOURCE_LOCATION`.
fn point_cast(
    fixture: &mut TestMap,
    caster: ObjectGuid,
    spell: u32,
    dest: Option<(f32, f32, f32)>,
    source: Option<(f32, f32, f32)>,
) {
    let mask = if dest.is_some() { 0x0040 } else { 0x0020 };
    cast_state::client_cast(
        fixture.map(),
        caster,
        spell,
        &super::ClientCastTargets {
            destination: dest,
            source,
            mask,
            ..super::ClientCastTargets::default()
        },
    );
}

/// The fixture for the point casts: the cast-time, range, radius and faction rows,
/// a mage who knows `spell`, and an enemy twenty yards east of him.
fn point_cast_fixture(spell: SpellTemplate) -> (TestMap, ObjectGuid, ObjectGuid) {
    /// The players' shared faction template.
    const PLAYER_TEMPLATE: u32 = 1;
    let id = spell.id;
    let mut fixture = TestMap::new().with_spells([spell]).with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        dbc.push_spell_range(RANGE_8_30, 8.0, 30.0);
        dbc.push_spell_radius(RADIUS_5, 5.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(FOE_TEMPLATE, 20, 0b10, 0b10, 0b01);
    });
    let caster = fixture.spawn_player(|player| {
        player.race = 1;
        player.class = CLASS_MAGE;
        player.level = 60;
        player.power = 1000;
        player.max_power = 1000;
        player.spells.push(id);
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.health = 1000;
        creature.max_health = 1000;
        creature.position.x = 20.0;
    });
    (fixture, caster, enemy)
}

/// A player's ground-targeted cast carries the point he clicked: Flamestrike aimed twenty yards
/// away starts its bar with no unit target, keeps the point across the bar, and burns the enemy
/// standing on it. A point past the spell's range is refused `OUT_OF_RANGE` before anything is paid.
///
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:259-264) and
/// `Spell::CheckRange` (:6252-6261)
#[tokio::test]
async fn a_client_ground_cast_carries_its_point_and_is_held_to_its_range() {
    const FLAMESTRIKE: u32 = 2120;
    let (mut fixture, caster, enemy) = point_cast_fixture(ground_nuke(
        FLAMESTRIKE,
        ENEMY_AOE_AT_DEST,
        spells::TARGET_FLAG_DEST_LOCATION,
    ));
    let start = Instant::now();

    point_cast(
        &mut fixture,
        caster,
        FLAMESTRIKE,
        Some((40.0, 0.0, 0.0)),
        None,
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::OUT_OF_RANGE.get()),
        "a point forty yards off is past the 30-yard range"
    );
    assert!(!fixture.map().sim.cast.pending.contains_key(&caster));

    point_cast(
        &mut fixture,
        caster,
        FLAMESTRIKE,
        Some((20.0, 0.0, 0.0)),
        None,
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "the point in range starts the cast"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(1000, Entity::health)
            < 1000,
        "the flames land on the clicked point, where the enemy stands"
    );
}

/// A cast naming only a source point is held to range, minimum range and line of sight to it, and
/// carries the point across its bar: the sphere around the source sweeps the enemy standing there,
/// twenty yards from the caster. A source inside the minimum range is refused `TOO_CLOSE`, one past
/// the maximum `OUT_OF_RANGE`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:253-258) and
/// `Spell::CheckRange` (:6263-6273)
#[tokio::test]
async fn a_client_source_cast_carries_its_point_and_is_held_to_its_range() {
    const SOURCE_NUKE: u32 = 4321;
    let mut source_nuke = ground_nuke(
        SOURCE_NUKE,
        ENEMY_AOE_AT_SRC,
        spells::TARGET_FLAG_SOURCE_LOCATION,
    );
    source_nuke.range_index = RANGE_8_30;
    let (mut fixture, caster, enemy) = point_cast_fixture(source_nuke);
    let start = Instant::now();

    point_cast(
        &mut fixture,
        caster,
        SOURCE_NUKE,
        None,
        Some((3.0, 0.0, 0.0)),
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::TOO_CLOSE.get()),
        "a source three yards off is inside the 8-yard minimum"
    );
    point_cast(
        &mut fixture,
        caster,
        SOURCE_NUKE,
        None,
        Some((40.0, 0.0, 0.0)),
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::OUT_OF_RANGE.get()),
        "a source forty yards off is past the 30-yard maximum"
    );
    assert!(!fixture.map().sim.cast.pending.contains_key(&caster));

    point_cast(
        &mut fixture,
        caster,
        SOURCE_NUKE,
        None,
        Some((20.0, 0.0, 0.0)),
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "the source in range starts the cast"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(1000, Entity::health)
            < 1000,
        "the sphere is centred on the source, where the enemy stands"
    );
    assert!(
        fixture.map().sim.cast.sources.is_empty(),
        "the source is exposed for the cast's execute alone"
    );
}

/// The `SpellCastTargets` block trailing the last `opcode` packet `observer` was sent, read from
/// the end of the body: the cast's own packets carry no ammo block, so the target block is last.
/// Answers `(mask, unit guid byte, x)`: the mask, the packed-guid byte that follows it when
/// `with_unit` (a `TARGET_FLAG_UNIT` mask), and the point's x coordinate.
fn trailing_point_block(
    fixture: &mut TestMap,
    observer: ObjectGuid,
    opcode: wire::ServerOpcode,
    with_unit: bool,
) -> Option<(u16, Option<u8>, f32)> {
    let body = fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode: sent, body } if sent == opcode => Some(body),
            _ => None,
        })
        .next_back()?;
    // mask (2) [+ packed unit guid (1, empty)] + x, y, z (12).
    let len = 2 + usize::from(with_unit) + 12;
    let block = body.get(body.len().checked_sub(len)?..)?;
    let mask = u16::from_le_bytes([*block.first()?, *block.get(1)?]);
    let unit = with_unit.then(|| block.get(2).copied()).flatten();
    let at = 2 + usize::from(with_unit);
    let x = f32::from_le_bytes(block.get(at..at + 4)?.try_into().ok()?);
    Some((mask, unit, x))
}

/// `SMSG_SPELL_START` and `SMSG_SPELL_GO` write the cast's `SpellCastTargets` as they are: a
/// ground-targeted cast's block is the destination the player clicked, not a unit. The start
/// carries the client's `TARGET_FLAG_DEST_LOCATION` alone; the go adds `TARGET_FLAG_UNIT` for the
/// enemy the area struck (`AddUnitTarget`), with an empty unit guid because the cast names none.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellStart` (:3931),
/// `Spell::SendSpellGo` (:3978), `Spell::AddUnitTarget` (:897-898), `SpellCastTargets::write`
/// (:283-325)
#[tokio::test]
async fn a_ground_casts_start_and_go_carry_its_destination() {
    const FLAMESTRIKE: u32 = 2120;
    let (mut fixture, caster, enemy) = point_cast_fixture(ground_nuke(
        FLAMESTRIKE,
        ENEMY_AOE_AT_DEST,
        spells::TARGET_FLAG_DEST_LOCATION,
    ));
    let start = Instant::now();
    let _ = fixture.drain_packets(caster);

    point_cast(
        &mut fixture,
        caster,
        FLAMESTRIKE,
        Some((20.0, 0.0, 0.0)),
        None,
    );
    assert_eq!(
        trailing_point_block(&mut fixture, caster, wire::opcodes::SMSG_SPELL_START, false),
        Some((0x0040, None, 20.0)),
        "the cast bar announces the clicked point"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(1000, Entity::health)
            < 1000,
        "the area struck the enemy"
    );
    assert_eq!(
        trailing_point_block(&mut fixture, caster, wire::opcodes::SMSG_SPELL_GO, true),
        Some((0x0042, Some(0), 20.0)),
        "the landing names the point, and a struck unit the cast never named"
    );
}

/// A possessing player's `CMSG_CAST_SPELL` hands the possessed creature the same target block: a
/// ground-targeted spell the creature knows starts on its bar with the clicked point, and bursts
/// there on the enemy twenty yards away.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
/// (:389-391, `new Spell(caster, spellInfo, TRIGGERED_NONE)->SpellStart(&targets)` with `caster`
/// the mover)
#[tokio::test]
async fn a_possessed_creatures_ground_cast_carries_its_destination() {
    const FLAMESTRIKE: u32 = 2120;
    let mut flamestrike = ground_nuke(
        FLAMESTRIKE,
        ENEMY_AOE_AT_DEST,
        spells::TARGET_FLAG_DEST_LOCATION,
    );
    flamestrike.mana_cost = 0;
    let (mut fixture, caster, enemy) = point_cast_fixture(flamestrike);
    let thrall = fixture.spawn_creature(|creature| {
        creature.faction = 1;
        creature.level = 60;
        creature.position.x = 1.0;
    });
    let now = Instant::now();
    fixture.map().sim.controlled.insert(
        thrall,
        crate::pets::Controlled {
            owner: caster,
            command: crate::pets::COMMAND_FOLLOW,
            react: crate::pets::REACT_DEFENSIVE,
            spells: vec![FLAMESTRIKE],
            autocast: Vec::new(),
            teach: Vec::new(),
            spells_disabled_until: now,
            next_follow_at: now,
            next_happiness_at: now,
            next_loyalty_at: now,
            next_focus_at: now,
            last_attack_command_at: None,
            stay_pos: None,
            mode_flags: crate::pets::mode::DEFAULT,
            name_timestamp: 0,
            aspect: crate::pets::Aspect::Charmed(crate::pets::Charmed {
                original_faction: 1,
                possess: true,
                advertised: true,
                start_position: None,
            }),
        },
    );

    point_cast(
        &mut fixture,
        caster,
        FLAMESTRIKE,
        Some((20.0, 0.0, 0.0)),
        None,
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&thrall)
            .and_then(|cast| cast.dest),
        Some((20.0, 0.0, 0.0)),
        "the possessed creature's bar carries the clicked point"
    );
    complete(&mut fixture, now + Duration::from_secs(4));
    assert!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(1000, Entity::health)
            < 1000,
        "the flames land on the clicked point, where the enemy stands"
    );
}

/// A `CMSG_USE_ITEM` carries its whole target block into the cast: an engineering bomb thrown at
/// the ground (Iron Grenade's `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`) keeps the clicked point
/// across its bar, announces it, and bursts there on the enemy twenty yards away.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleUseItemOpcode` (:120,
/// `recvPacket >> targets`) → classic/src/game/Entities/Player.cpp `Player::CastItemUseSpell`
/// (`spell->SpellStart(&targets)`)
#[tokio::test]
async fn an_item_use_carries_its_destination() {
    use crate::items::{ItemUse, ItemUseSpell};
    const GRENADE: u32 = 4068;
    const GRENADE_ITEM: u32 = 4390;
    let (mut fixture, caster, enemy) = point_cast_fixture(ground_nuke(
        GRENADE,
        ENEMY_AOE_AT_DEST,
        spells::TARGET_FLAG_DEST_LOCATION,
    ));
    fixture.map().sim.item_store = std::sync::Arc::new(crate::items::ItemUseStore::from_rows(
        [(
            GRENADE_ITEM,
            ItemUse {
                spells: vec![ItemUseSpell {
                    index: 0,
                    spell: GRENADE,
                    charges: 0,
                    cooldown_ms: -1,
                    category: 0,
                    category_cooldown_ms: -1,
                    no_delay: false,
                }],
                equip_spells: Vec::new(),
                combat_spells: Vec::new(),
            },
        )],
        [],
    ));
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        let mut grenade = OwnedItem::test_dummy(4_390_001);
        grenade.entry = GRENADE_ITEM;
        grenade.bag = crate::update::BUILTIN_BAG;
        grenade.slot = 23;
        grenade.inventory_type = 0;
        player.items.push(grenade);
    }
    let start = Instant::now();
    let _ = fixture.drain_packets(caster);

    fixture.map().use_item_with_block(
        caster,
        crate::update::BUILTIN_BAG,
        23,
        0,
        &super::ClientCastTargets {
            destination: Some((20.0, 0.0, 0.0)),
            mask: 0x0040,
            ..super::ClientCastTargets::default()
        },
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "the throw at a point in range starts"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .and_then(|cast| cast.dest),
        Some((20.0, 0.0, 0.0)),
        "the clicked point rides the cast bar"
    );
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(1000, Entity::health)
            < 1000,
        "the grenade bursts on the clicked point, where the enemy stands"
    );
}

/// `Spell::CheckCast`'s "check targets" loop at a player's cast start: a `TARGET_UNIT_FRIEND` spell
/// aimed at a hostile creature, a `TARGET_UNIT_PARTY` one at a friendly player outside the caster's
/// party, and either with no unit at all are refused `SPELL_FAILED_BAD_TARGETS`; a
/// `TARGET_UNIT_CASTER_PET` one with no pet `SPELL_FAILED_NO_PET`. The friendly spell at the friend
/// starts.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5046-5094)
#[tokio::test]
async fn a_players_cast_needs_a_unit_its_target_modes_admit() {
    /// `TARGET_UNIT_PARTY`.
    const TARGET_UNIT_PARTY: u32 = 35;
    const BLESSING: u32 = 19_740;
    const PARTY_BUFF: u32 = 19_741;
    const PET_BUFF: u32 = 19_742;
    let aimed = |id: u32, mode: u32| {
        let mut aimed = spell(id);
        aimed.effect = [EFFECT_DUMMY, 0, 0];
        aimed.implicit_target_a = [mode, 0, 0];
        aimed.casting_time_index = CAST_INSTANT;
        aimed.range_index = RANGE_30;
        aimed
    };
    let mut fixture = friendly_players(TestMap::new().with_spells([
        aimed(BLESSING, TARGET_UNIT_FRIEND),
        aimed(PARTY_BUFF, TARGET_UNIT_PARTY),
        aimed(PET_BUFF, spells::TARGET_UNIT_CASTER_PET),
    ]));
    let paladin = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player
            .spells
            .extend_from_slice(&[BLESSING, PARTY_BUFF, PET_BUFF]);
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 5.0;
    });
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    let _ = fixture.drain_packets(paladin);

    assert!(!cast(&mut fixture, paladin, BLESSING, Some(foe)));
    assert_eq!(
        last_failure(&mut fixture, paladin),
        Some(Reason::BAD_TARGETS.get()),
        "a friendly spell is refused at a hostile unit"
    );
    assert!(!cast(&mut fixture, paladin, BLESSING, None));
    assert_eq!(
        last_failure(&mut fixture, paladin),
        Some(Reason::BAD_TARGETS.get()),
        "a single-unit spell naming no unit is refused"
    );
    assert!(!cast(&mut fixture, paladin, PARTY_BUFF, Some(friend)));
    assert_eq!(
        last_failure(&mut fixture, paladin),
        Some(Reason::BAD_TARGETS.get()),
        "a party spell is refused at a friend outside the party"
    );
    assert!(!cast(&mut fixture, paladin, PET_BUFF, None));
    assert_eq!(
        last_failure(&mut fixture, paladin),
        Some(Reason::NO_PET.get()),
        "a pet spell is refused to a caster with no pet"
    );
    assert!(cast(&mut fixture, paladin, BLESSING, Some(friend)));
    assert_eq!(
        last_failure(&mut fixture, paladin),
        None,
        "the friendly spell at the friend goes off"
    );
}

/// `Spell::CheckCast` has no early "an offensive spell needs a unit or a point" gate: a damage
/// spell naming no unit whose effect lands on its own caster (`TARGET_UNIT_CASTER`, which the
/// "check targets" loop never checks) starts, while an offensive single-unit spell naming none is
/// refused `BAD_TARGETS` by that loop.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4802-4816 the unit-less
/// target block, :5046-5094 "check targets")
#[tokio::test]
async fn an_offensive_cast_naming_no_unit_is_held_only_to_its_target_modes() {
    const SELF_BURN: u32 = 19_750;
    const BOLT: u32 = 19_751;
    let mut self_burn = nuke(SELF_BURN);
    self_burn.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    self_burn.casting_time_index = CAST_INSTANT;
    let mut bolt = nuke(BOLT);
    bolt.casting_time_index = CAST_INSTANT;
    let mut fixture = friendly_players(TestMap::new().with_spells([self_burn, bolt]));
    let caster = mage(&mut fixture, &[SELF_BURN, BOLT]);
    let _ = fixture.drain_packets(caster);

    assert!(!cast(&mut fixture, caster, BOLT, None));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "a single-enemy spell naming no unit is refused by the check-targets loop"
    );
    assert!(
        cast(&mut fixture, caster, SELF_BURN, None),
        "a damage spell aimed at its own caster needs no named unit"
    );
    assert_eq!(last_failure(&mut fixture, caster), None);
}

/// The target block's self arms at a player's cast start: a `SPELL_ATTR_EX_EXCLUDE_CASTER` spell
/// the player names himself for, and Fire Shield (warlock family, icon 16) at its own caster, are
/// refused `SPELL_FAILED_BAD_TARGETS`. The exclusion leaves a self-targeting cast — one naming no
/// unit whose effect is `TARGET_UNIT_CASTER` — alone, and the same spell at a friend starts.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4876-4907)
#[tokio::test]
async fn an_explicit_self_cast_meets_the_exclude_caster_and_fire_shield_arms() {
    /// `SPELLFAMILY_WARLOCK`.
    const SPELLFAMILY_WARLOCK: u32 = 5;
    /// Fire Shield's `SpellIconID`.
    const FIRE_SHIELD_ICON: u32 = 16;
    const EXCLUDING: u32 = 19_750;
    const SELF_EXCLUDING: u32 = 19_751;
    const FIRE_SHIELD: u32 = 2947;
    let aimed = |id: u32, mode: u32| {
        let mut aimed = spell(id);
        aimed.effect = [EFFECT_DUMMY, 0, 0];
        aimed.implicit_target_a = [mode, 0, 0];
        aimed.casting_time_index = CAST_INSTANT;
        aimed.range_index = RANGE_30;
        aimed
    };
    let mut excluding = aimed(EXCLUDING, TARGET_UNIT_FRIEND);
    excluding.attributes_ex |= spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut self_excluding = aimed(SELF_EXCLUDING, TARGET_UNIT_CASTER);
    self_excluding.attributes_ex |= spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut fire_shield = aimed(FIRE_SHIELD, TARGET_UNIT_FRIEND);
    fire_shield.family_name = SPELLFAMILY_WARLOCK;
    fire_shield.icon_id = FIRE_SHIELD_ICON;
    let mut fixture =
        friendly_players(TestMap::new().with_spells([excluding, self_excluding, fire_shield]));
    let warlock = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player
            .spells
            .extend_from_slice(&[EXCLUDING, SELF_EXCLUDING, FIRE_SHIELD]);
    });
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.position.x = 5.0;
    });
    let _ = fixture.drain_packets(warlock);

    assert!(!cast(&mut fixture, warlock, EXCLUDING, Some(warlock)));
    assert_eq!(
        last_failure(&mut fixture, warlock),
        Some(Reason::BAD_TARGETS.get()),
        "an exclude-caster spell named at its own caster is refused"
    );
    assert!(!cast(&mut fixture, warlock, FIRE_SHIELD, Some(warlock)));
    assert_eq!(
        last_failure(&mut fixture, warlock),
        Some(Reason::BAD_TARGETS.get()),
        "Fire Shield is refused at its own caster"
    );
    assert!(cast(&mut fixture, warlock, SELF_EXCLUDING, None));
    assert_eq!(
        last_failure(&mut fixture, warlock),
        None,
        "a self-targeting cast is not an explicit self-cast"
    );
    assert!(cast(&mut fixture, warlock, EXCLUDING, Some(friend)));
    assert!(cast(&mut fixture, warlock, FIRE_SHIELD, Some(friend)));
    assert_eq!(
        last_failure(&mut fixture, warlock),
        None,
        "both go off at a friend"
    );
}

/// A triggered cast's `SpellCastTargets` decides its `CheckCast(true)` target block: upstream's
/// `Unit::CastSpell(this, …)` names the caster (`setUnitTarget` flags `TARGET_FLAG_UNIT`), so an
/// exclude-caster spell aimed at its own caster is refused, and an Execute-shaped dummy finds the
/// caster as `m_targets.getUnitTarget()` and goes off on a caster below a fifth of its health;
/// `CastSpell(nullptr, …)` names nothing, so the same exclude-caster spell is the selfTargeting cast
/// and goes off, while the Execute dummy has no unit target and is refused.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495) →
/// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4802-4815 selfTargeting, :4902-4908 the
/// exclude-caster arm, :5281-5287 Execute's `getUnitTarget()` health gate)
#[tokio::test]
async fn a_triggered_self_cast_and_a_no_unit_cast_meet_different_target_blocks() {
    const EXCLUDING: u32 = 900_065;
    const EXECUTE_LIKE: u32 = 900_066;
    /// Execute's `SpellIconID`.
    const EXECUTE_ICON: u32 = 1648;
    let mut excluding = marker(EXCLUDING, TARGET_UNIT_CASTER, 0);
    excluding.attributes_ex |= spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut execute = spell(EXECUTE_LIKE);
    execute.effect = [EFFECT_DUMMY, 0, 0];
    execute.icon_id = EXECUTE_ICON;
    let mut fixture = friendly_players(TestMap::new().with_spells([excluding, execute]));
    let caster = mage(&mut fixture, &[]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.race = 1;
        player.health = player.max_health / 10;
    }
    let _ = fixture.drain_packets(caster);

    cast_state::cast_triggered_at_unit(fixture.map(), caster, EXCLUDING, caster);
    assert!(!has_aura(&mut fixture, caster, EXCLUDING));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "CastSpell(this) of an exclude-caster spell is refused"
    );
    cast_state::cast_triggered_untargeted(fixture.map(), caster, EXCLUDING);
    assert!(
        has_aura(&mut fixture, caster, EXCLUDING),
        "CastSpell(nullptr) of it is the selfTargeting cast and lands"
    );
    assert_eq!(last_failure(&mut fixture, caster), None);

    cast_state::cast_triggered_untargeted(fixture.map(), caster, EXECUTE_LIKE);
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "CastSpell(nullptr) of the Execute dummy has no unit target"
    );
    cast_state::cast_triggered_at_unit(fixture.map(), caster, EXECUTE_LIKE, caster);
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "CastSpell(this) of it reads the caster's own health"
    );
}

/// The `SpellCastTargets` block a triggered cast's `SMSG_SPELL_GO` writes: a script's
/// `DoCastSpellIfCan(nullptr, …, CAST_TRIGGERED)` names no unit (mask without `TARGET_FLAG_UNIT`,
/// no guid), its `DoCastSpellIfCan(m_creature, …)` names the creature itself, and the explicit
/// [`super::ScriptCtx`] pair says which one a content script means.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan` (:160-235) →
/// classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495) →
/// classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` (`data << m_targets`, :3978)
#[tokio::test]
async fn a_triggered_no_unit_cast_writes_no_unit_into_its_spell_go() {
    const AURA: u32 = 900_067;
    /// `TARGET_FLAG_UNIT`.
    const UNIT: u16 = 0x0002;
    let mut aura = marker(AURA, TARGET_UNIT_CASTER, 0);
    // A visual, so the triggered cast is sent to clients (`IsNeedSendToClient`).
    aura.spell_visual = 254;
    let mut fixture = dbc_rows(TestMap::new().with_spells([aura]));
    let watcher = mage(&mut fixture, &[]);
    let creature = fixture.spawn_creature(|creature| creature.level = 60);
    let go_targets = |fixture: &mut TestMap| {
        fixture
            .drain_packets(watcher)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == AURA => {
                            Some((go.targets.mask, go.targets.unit_target))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let _ = fixture.drain_packets(watcher);

    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: creature,
    };
    assert!(ctx.cast_with_flags(None, AURA, crate::ai::cast_flag::TRIGGERED));
    assert_eq!(
        go_targets(&mut fixture),
        vec![(0, None)],
        "DoCastSpellIfCan(nullptr) names no unit"
    );
    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: creature,
    };
    assert!(ctx.cast_with_flags(Some(creature), AURA, crate::ai::cast_flag::TRIGGERED));
    assert_eq!(
        go_targets(&mut fixture),
        vec![(UNIT, Some(creature.raw()))],
        "DoCastSpellIfCan(m_creature) names the creature"
    );
    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: creature,
    };
    ctx.cast_triggered_untargeted(AURA);
    ctx.cast_triggered_at_self(AURA);
    assert_eq!(
        go_targets(&mut fixture),
        vec![(0, None), (UNIT, Some(creature.raw()))],
        "the ScriptCtx pair says which"
    );
    // The world-core sites are classified against their originals: an event handler's
    // `caster->CastSpell(nullptr, …)` names nothing, and its `trigger->CastSpell(target, …)` at the
    // caster itself names it.
    let mut ctx = super::EventCtx {
        task: fixture.map(),
        source: creature,
        target: creature,
    };
    ctx.creature_cast_triggered(creature, AURA);
    ctx.creature_cast_triggered_at(creature, creature, AURA);
    assert_eq!(
        go_targets(&mut fixture),
        vec![(0, None), (UNIT, Some(creature.raw()))],
        "CastSpell(nullptr) and CastSpell(target) at the caster"
    );
}

/// An untriggered creature cast that names no unit — `DoCastSpellIfCan(nullptr, …)` — starts a
/// `Spell` whose `SpellCastTargets` mask is 0: its `SMSG_SPELL_START` and `SMSG_SPELL_GO` name no
/// unit, and `CheckCast`'s target block is skipped, so an exclude-caster area spell with no
/// caster-targeted effect is not refused as a self-cast. `DoCastSpellIfCan(m_creature, …)` still
/// names the creature, and that exclude-caster spell is then refused.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan` (:160-235) →
/// classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495, `setUnitTarget(nullptr)`
/// returns at once) → classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4801-4815 `if
/// (target)`, :4897-4903 the exclude-caster arm), `Spell::SendSpellStart` (:3931)
#[tokio::test]
async fn an_untriggered_no_unit_creature_cast_names_no_unit() {
    const NOVA: u32 = 900_068;
    let mut nova = spell(NOVA);
    nova.effect = [EFFECT_DUMMY, 0, 0];
    nova.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
    nova.attributes_ex = spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    nova.spell_visual = 254;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nova]));
    let watcher = mage(&mut fixture, &[]);
    let creature = fixture.spawn_creature(|creature| creature.level = 60);
    let masks = |fixture: &mut TestMap| {
        fixture
            .drain_packets(watcher)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body } => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::SpellStart(start))
                            if start.spell_id == NOVA =>
                        {
                            Some(("start", start.targets.mask, start.targets.unit_target))
                        }
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == NOVA => {
                            Some(("go", go.targets.mask, go.targets.unit_target))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let _ = fixture.drain_packets(watcher);

    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: creature,
    };
    assert!(
        ctx.cast_with_flags(None, NOVA, 0),
        "an exclude-caster spell cast at nothing is not a self-cast"
    );
    assert_eq!(
        masks(&mut fixture),
        vec![("start", 0, None), ("go", 0, None)],
        "DoCastSpellIfCan(nullptr) names no unit"
    );
    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: creature,
    };
    assert!(
        !ctx.cast_with_flags(Some(creature), NOVA, 0),
        "DoCastSpellIfCan(m_creature) of an exclude-caster spell is refused"
    );
}

/// A spell whose effect 0 targets its caster and whose effect 1 is `TARGET_UNIT_ENEMY`: "if 0
/// spell effect empty - client not send target data (need use selection)".
fn selection_retarget_spell(id: u32) -> SpellTemplate {
    let mut retarget = spell(id);
    retarget.effect = [EFFECT_APPLY_AURA, EFFECT_SCHOOL_DAMAGE, 0];
    retarget.apply_aura = [AURA_DUMMY, 0, 0];
    retarget.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0];
    retarget.base_points = [0, 9, 0];
    retarget.base_dice = [0, 1, 0];
    retarget.die_sides = [0, 1, 0];
    retarget.range_index = RANGE_30;
    retarget
}

/// A player's cast that names no unit (`TARGET_FLAG_SELF`) of a spell whose effect 1 is
/// `TARGET_UNIT_ENEMY` is re-aimed at the player's selection by `CheckCast` — `setUnitTarget`, so
/// the cast then names it and strikes it — and with nothing selected it is
/// `SPELL_FAILED_BAD_TARGETS`. Both the client's untriggered cast and a triggered
/// `CastSpell(nullptr, …)` by a player meet the arm.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4876-4891)
#[tokio::test]
async fn a_player_self_cast_with_an_enemy_effect_one_retargets_at_the_selection() {
    const RETARGET: u32 = 900_069;
    let mut fixture =
        friendly_players(TestMap::new().with_spells([selection_retarget_spell(RETARGET)]));
    let caster = mage(&mut fixture, &[RETARGET]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.race = 1;
    }
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    let health = |fixture: &mut TestMap| match fixture.map().sim.map.get(foe) {
        Some(Entity::Creature(creature)) => creature.health,
        _ => 0,
    };
    let full = health(&mut fixture);
    let _ = fixture.drain_packets(caster);

    // An untriggered server cast (no opcode handler, so no `HasMissingTargetFromClient` fill)
    // with nothing selected.
    fixture.map().sim.cast.next_server_cast = true;
    assert!(!cast(&mut fixture, caster, RETARGET, None));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "no selection: SPELL_FAILED_BAD_TARGETS"
    );
    // The same cast with the foe selected.
    fixture.map().sim.selections.insert(caster, foe);
    fixture.map().sim.cast.next_server_cast = true;
    assert!(
        cast(&mut fixture, caster, RETARGET, None),
        "the cast is re-aimed at the selection"
    );
    assert_eq!(health(&mut fixture), full - 10, "the selection is struck");
    assert!(
        has_aura(&mut fixture, caster, RETARGET),
        "the caster's own effect"
    );

    // A triggered `CastSpell(nullptr, …)` by the player meets the same arm.
    fixture.map().sim.selections.remove(&caster);
    let _ = fixture.drain_packets(caster);
    assert!(!cast_state::cast_triggered_untargeted(
        fixture.map(),
        caster,
        RETARGET
    ));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::BAD_TARGETS.get()),
        "a triggered cast with no selection: SPELL_FAILED_BAD_TARGETS"
    );
    fixture.map().sim.selections.insert(caster, foe);
    assert!(cast_state::cast_triggered_untargeted(
        fixture.map(),
        caster,
        RETARGET
    ));
    assert_eq!(
        health(&mut fixture),
        full - 20,
        "the triggered cast strikes the selection"
    );
}

/// A near-caster unit mode (`TARGET_UNIT_ENEMY_NEAR_CASTER`, `_FRIEND_NEAR_CASTER`,
/// `TARGET_UNIT_NEAR_CASTER`) clears its cast's `SpellCastTargets` mask when it fills
/// (`m_targets.m_targetMask = 0`), so `SMSG_SPELL_GO` names a unit only when the sweep struck one
/// other than the caster (`AddUnitTarget` re-flags `TARGET_FLAG_UNIT`): a creature's
/// `CastSpell(this, …)` of Spirit Steal's `TARGET_UNIT_NEAR_CASTER` with nobody else about writes a
/// zero mask, though its block named the creature. With a player beside it the unit flag is back,
/// still naming the unit the block named.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2162-2166),
/// `Spell::AddUnitTarget` (:897-898), `SpellCastTargets::write` (:283-295)
#[tokio::test]
async fn a_near_caster_fill_clears_the_spell_go_target_mask() {
    const NEAR: u32 = 900_071;
    /// `TARGET_UNIT_NEAR_CASTER`.
    const NEAR_CASTER: u32 = 4;
    const RADIUS_15: u32 = 13;
    /// `TARGET_FLAG_UNIT`.
    const UNIT: u16 = 0x0002;
    let mut near = marker(NEAR, NEAR_CASTER, 0);
    near.radius_index = [RADIUS_15, 0, 0];
    near.spell_visual = 254;
    let mut fixture = dbc_rows(
        TestMap::new()
            .with_spells([near])
            .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0)),
    );
    let watcher = mage(&mut fixture, &[]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(watcher) {
        player.position.x = 100.0;
    }
    let creature = fixture.spawn_creature(|creature| creature.level = 60);
    let go_targets = |fixture: &mut TestMap| {
        fixture
            .drain_packets(watcher)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == NEAR => {
                            Some((go.targets.mask, go.targets.unit_target))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let _ = fixture.drain_packets(watcher);

    cast_state::cast_triggered_at_unit(fixture.map(), creature, NEAR, creature);
    assert_eq!(
        go_targets(&mut fixture),
        vec![(0, None)],
        "only the caster was struck: the cleared mask names no unit"
    );

    let bystander = mage(&mut fixture, &[]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(bystander) {
        player.position.x = 3.0;
    }
    cast_state::cast_triggered_at_unit(fixture.map(), creature, NEAR, creature);
    assert_eq!(
        go_targets(&mut fixture),
        vec![(UNIT, Some(creature.raw()))],
        "a struck bystander flags the unit back, naming the block's unit"
    );
}

/// A spell script hears the targets its cast missed: the miss arm of `DoAllEffectOnTarget` runs
/// `OnHit(missInfo)` before the miss's procs, so a curse an evading target avoids still reaches its
/// script, told how it was avoided — and its landed twin reaches `on_hit`, not `on_miss`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1322-1324,
/// `else if (procAttacker || procVictim) { OnHit(missInfo); … }`)
#[tokio::test]
async fn a_spell_script_hears_the_targets_its_cast_missed() {
    const CURSE: u32 = 90_131;
    const HEARD_MISS: u32 = 90_132;
    const HEARD_HIT: u32 = 90_133;
    struct Recorder;
    impl crate::scripts::SpellScript for Recorder {
        fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, caster: ObjectGuid) {
            ctx.creature_cast_triggered_at_self(caster, HEARD_HIT);
        }
        fn on_miss(
            &self,
            ctx: &mut super::ScriptCtx<'_>,
            caster: ObjectGuid,
            miss: spells::SpellMiss,
        ) {
            assert_eq!(miss, spells::SpellMiss::EVADE, "told how it was avoided");
            ctx.creature_cast_triggered_at_self(caster, HEARD_MISS);
        }
    }
    let marker = |id: u32| {
        let mut marker = spell(id);
        marker.effect = [EFFECT_APPLY_AURA, 0, 0];
        marker.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        marker.apply_aura = [AURA_DUMMY, 0, 0];
        marker
    };
    let mut curse = spell(CURSE);
    curse.effect = [EFFECT_APPLY_AURA, 0, 0];
    curse.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    curse.apply_aura = [AURA_DUMMY, 0, 0];
    curse.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new()
        .with_spells([curse, marker(HEARD_MISS), marker(HEARD_HIT)])
        .with_spell_scripts([(
            CURSE,
            Box::new(Recorder) as Box<dyn crate::scripts::SpellScript>,
        )]);
    let player = mage(&mut fixture, &[CURSE]);
    let [evader, victim] = two_enemies(&mut fixture, [5.0, -5.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(10));
    let heard = |fixture: &mut TestMap, id: u32| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(player)
            .iter()
            .filter(|aura| aura.spell == id)
            .count()
    };

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, CURSE, evader, 0, None, None, true);
    assert_eq!(
        heard(&mut fixture, HEARD_MISS),
        1,
        "the evaded curse is heard"
    );
    assert_eq!(heard(&mut fixture, HEARD_HIT), 0, "as a miss");

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, CURSE, victim, 0, None, None, true);
    assert_eq!(
        heard(&mut fixture, HEARD_HIT),
        1,
        "the landed curse is a hit"
    );
}

/// One event a [`TargetWalkRecorder`] heard: a unit's miss arm or a target's hit, and whether the
/// caster already held the cast-end proc's buff when it ran.
#[derive(Debug, PartialEq, Eq)]
enum WalkEvent {
    Missed(ObjectGuid, bool),
    Hit(ObjectGuid, bool),
}

/// A test script recording, in order, each target its cast processes — `OnHit(missInfo)` for an
/// avoider, `OnHit` for a struck unit or gameobject — together with whether the caster held
/// `cast_end_buff` at that moment, which is how the cast-end proc's place in the walk shows.
struct TargetWalkRecorder {
    caster: ObjectGuid,
    cast_end_buff: u32,
    events: std::sync::Arc<parking_lot::Mutex<Vec<WalkEvent>>>,
}

impl TargetWalkRecorder {
    fn cast_end_raised(&self, ctx: &super::ScriptCtx<'_>) -> bool {
        ctx.task
            .sim
            .aura
            .book
            .of(self.caster)
            .iter()
            .any(|aura| aura.spell == self.cast_end_buff)
    }
}

impl crate::scripts::SpellScript for TargetWalkRecorder {
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        let raised = self.cast_end_raised(ctx);
        self.events.lock().push(WalkEvent::Hit(ctx.me, raised));
    }
    fn on_miss(
        &self,
        ctx: &mut super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        _miss: spells::SpellMiss,
    ) {
        let raised = self.cast_end_raised(ctx);
        self.events.lock().push(WalkEvent::Missed(ctx.me, raised));
    }
}

/// `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER`.
const TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER: u32 = 40;
/// The self aura the cast-end proc of [`cast_end_walk_fixture`] grants.
const CAST_END_BUFF: u32 = 90_902;

/// The log a [`TargetWalkRecorder`] writes.
type WalkLog = std::sync::Arc<parking_lot::Mutex<Vec<WalkEvent>>>;

/// The cast-end scenario the target-walk tests share: a level-60 mage holding a proc aura whose
/// `spell_proc_event` row names `PROC_EX_CAST_END` (Elemental Focus's shape) and grants it the
/// [`CAST_END_BUFF`] self aura, and `cast` — bound to a [`TargetWalkRecorder`] — in the store
/// with its `spell_script_target` rows `(spell, kind, entry)`. Returns the fixture, the mage and
/// the recorder's log.
fn cast_end_walk_fixture(
    cast: &SpellTemplate,
    script_targets: &[(u32, u8, u32)],
) -> (TestMap, ObjectGuid, WalkLog) {
    let events = WalkLog::default();
    let (fixture, player) = cast_end_fixture(cast, script_targets, &[], |player| {
        vec![(
            cast.id,
            Box::new(TargetWalkRecorder {
                caster: player,
                cast_end_buff: CAST_END_BUFF,
                events: std::sync::Arc::clone(&events),
            }) as Box<dyn crate::scripts::SpellScript>,
        )]
    });
    (fixture, player, events)
}

/// The scenario of [`cast_end_walk_fixture`] with `extra` templates in the store and the scripts
/// `scripts` hands back for the mage bound. Returns the fixture and the mage.
fn cast_end_fixture(
    cast: &SpellTemplate,
    script_targets: &[(u32, u8, u32)],
    extra: &[SpellTemplate],
    scripts: impl FnOnce(ObjectGuid) -> Vec<(u32, Box<dyn crate::scripts::SpellScript>)>,
) -> (TestMap, ObjectGuid) {
    const FOCUS: u32 = 90_901;
    let mut focus = spell(FOCUS);
    focus.apply_aura = [auras::AURA_PROC_TRIGGER_SPELL, 0, 0];
    focus.effect_trigger_spell = [CAST_END_BUFF, 0, 0];
    focus.proc_flags = spells::PROC_FLAG_DEAL_HARMFUL_SPELL;
    focus.proc_chance = 100;
    let mut fixture =
        dbc_rows(TestMap::new()).with_dbc(|dbc| dbc.push_spell_radius(RADIUS_15, 15.0));
    let mut store = spells::SpellStore::from_templates(
        [focus.clone(), self_aura(CAST_END_BUFF, 0), cast.clone()]
            .into_iter()
            .chain(extra.iter().cloned()),
    )
    .with_script_targets(script_targets.iter().map(|&(id, kind, target_entry)| {
        (
            id,
            spells::ScriptTarget {
                kind,
                target_entry,
                inverse_effect_mask: 0,
            },
        )
    }));
    store.insert_proc_event(
        FOCUS,
        spells::SpellProcEvent {
            school_mask: 0,
            spell_family_name: 0,
            spell_family_mask: [0; 3],
            proc_flags: 0,
            proc_ex: spells::PROC_EX_CAST_END,
            ppm_rate: 0.0,
            custom_chance: 0.0,
            cooldown: 0,
        },
    );
    fixture.map().sim.spell_store = std::sync::Arc::new(store);
    let player = mage(&mut fixture, &[cast.id]);
    fixture.map().sim.aura.book.apply_passive(
        player,
        &focus,
        [
            (auras::AURA_PROC_TRIGGER_SPELL, CAST_END_BUFF),
            (0, 0),
            (0, 0),
        ],
        Instant::now().into(),
        None,
        None,
    );
    let mut fixture = fixture.with_spell_scripts(scripts(player));
    let _ = fixture.drain_packets(player);
    (fixture, player)
}

/// A cast every unit avoided runs its walk in upstream's order: `Spell::cast` raises the cast-end
/// proc BEFORE `handle_immediate`, and `handle_immediate` walks `m_UniqueTargetInfo` (the unit
/// avoiders) before `m_UniqueGOTargetInfo`. A bolt evaded by its enemy with a second effect on a
/// scripted gameobject therefore runs the cast-end proc, then the enemy's miss arm, then the
/// object's hit. The port ran the gameobject first and the cast-end proc last.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3345-3352) →
/// `Spell::handle_immediate` (:3360-3370)
#[tokio::test]
async fn an_all_avoided_cast_raises_its_cast_end_before_walking_units_then_objects() {
    const BOLT: u32 = 90_903;
    const ALTAR: u32 = 90_904;
    let mut bolt = spell(BOLT);
    bolt.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_DUMMY, 0];
    bolt.base_points = [99, 0, 0];
    bolt.base_dice = [1, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER, 0];
    bolt.radius_index = [0, RADIUS_15, 0];
    bolt.range_index = RANGE_30;
    let (mut fixture, player, events) = cast_end_walk_fixture(&bolt, &[(BOLT, 0, ALTAR)]);
    let [evader, _] = two_enemies(&mut fixture, [5.0, -40.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(30));
    let altar = fixture.spawn_gameobject(|object| {
        object.entry = ALTAR;
        object.position.x = 3.0;
    });

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, BOLT, evader, 0, None, None, true);

    assert_eq!(
        *events.lock(),
        vec![WalkEvent::Missed(evader, true), WalkEvent::Hit(altar, true)],
        "the cast-end proc first, then the unit's miss arm, then the gameobject"
    );
}

/// A partially struck instant walks its units once, in `m_UniqueTargetInfo` gathering order,
/// running each entry's hit or miss arm in turn. An enemy gathered first (the explicit target of
/// slot 0) that evades is processed before an enemy the slot-1 sweep gathered after it and struck,
/// and both after the cast-end proc. The port landed every struck unit first and walked the
/// avoiders as a block after them.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_immediate` (:3364-3365) →
/// `Spell::DoAllEffectOnTarget`
#[tokio::test]
async fn a_partially_struck_instant_walks_hits_and_avoiders_in_gathering_order() {
    const SWEEP: u32 = 90_905;
    let mut sweep = spell(SWEEP);
    sweep.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    sweep.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_SCHOOL_DAMAGE, 0];
    sweep.base_points = [99, 99, 0];
    sweep.base_dice = [1, 1, 0];
    sweep.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_LOCATION_CASTER_SRC, 0];
    sweep.implicit_target_b = [0, ENEMY_AOE_AT_SRC, 0];
    sweep.radius_index = [0, RADIUS_15, 0];
    sweep.range_index = RANGE_30;
    sweep.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let (mut fixture, player, events) = cast_end_walk_fixture(&sweep, &[]);
    let [evader, struck] = two_enemies(&mut fixture, [5.0, 8.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(30));

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, SWEEP, evader, 0, None, None, true);

    assert_eq!(
        *events.lock(),
        vec![
            WalkEvent::Missed(evader, true),
            WalkEvent::Hit(struck, true)
        ],
        "the evader gathered first is walked first, the struck enemy after it"
    );
}

/// What a [`ProbeRecorder`] reads off the map as its spell is processed on a target.
type Probe = Box<dyn Fn(&super::MapState) -> Vec<bool> + Send + Sync>;

/// The log a [`ProbeRecorder`] writes: each target its spell was processed on (`OnHit` with
/// `SPELL_MISS_NONE`), in order, with what its probe read at that moment.
type ProbeLog = std::sync::Arc<parking_lot::Mutex<Vec<(ObjectGuid, Vec<bool>)>>>;

/// A test script recording, in order, each target its spell lands on together with what `probe`
/// read off the map then — how a step of the cast's own order (its cooldown, its cast item, its
/// channel, its cast-end proc) shows against its target walk.
struct ProbeRecorder {
    probe: Probe,
    events: ProbeLog,
}

impl crate::scripts::SpellScript for ProbeRecorder {
    fn on_hit(&self, ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
        let seen = (self.probe)(ctx.task);
        self.events.lock().push((ctx.me, seen));
    }
}

/// A [`ProbeRecorder`] for `spell` writing to `events`.
fn probe_script(
    spell: u32,
    events: &ProbeLog,
    probe: impl Fn(&super::MapState) -> Vec<bool> + Send + Sync + 'static,
) -> (u32, Box<dyn crate::scripts::SpellScript>) {
    (
        spell,
        Box::new(ProbeRecorder {
            probe: Box::new(probe),
            events: std::sync::Arc::clone(events),
        }) as Box<dyn crate::scripts::SpellScript>,
    )
}

/// Whether `who` holds an aura of `spell`, read off the map a probe is handed.
fn holds(map: &super::MapState, who: ObjectGuid, spell: u32) -> bool {
    map.sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// An instant with a caster-targeted effect beside its enemy effect processes the caster's own
/// entry in the immediate phase ("process self immediately"), BEFORE the cast-end proc, and the
/// enemy after it in `handle_immediate`. The port landed the caster's entry inside the target
/// walk, after the cast-end proc and (landing alone) after the enemy.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3476-3484) →
/// `Spell::cast` (:3344-3352) → `Spell::handle_immediate` (:3364-3365)
#[tokio::test]
async fn an_instant_processes_its_casters_own_entry_before_its_cast_end() {
    const STRIKE: u32 = 90_906;
    let mut strike = spell(STRIKE);
    strike.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    strike.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_DUMMY, 0];
    strike.base_points = [99, 0, 0];
    strike.base_dice = [1, 0, 0];
    strike.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    strike.range_index = RANGE_30;
    strike.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let (mut fixture, player, events) = cast_end_walk_fixture(&strike, &[]);
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, STRIKE, enemy, 0, None, None, true);

    assert_eq!(
        *events.lock(),
        vec![WalkEvent::Hit(player, false), WalkEvent::Hit(enemy, true)],
        "the caster's own entry before the cast-end proc, the enemy after it"
    );
}

/// `ProcSpellAuraTriggers` runs at the end of the immediate phase: after the caster's own entry,
/// BEFORE the cast-end proc and before `handle_immediate` processes any other target. A
/// target-trigger aura (Relentless Strikes' shape) affecting an instant therefore has cast its
/// spell by the time the enemy is struck, and the cast-end proc comes after it. The port fired
/// the triggers from inside the landing, after the enemy and after the cast-end proc.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3486,
/// `ProcSpellAuraTriggers()`) → `Spell::cast` (:3344-3352)
#[tokio::test]
async fn an_instants_target_triggers_fire_before_its_cast_end_and_its_walk() {
    const STRIKE: u32 = 90_909;
    const TRIGGERING: u32 = 90_910;
    const TRIGGERED: u32 = 90_911;
    let mut strike = spell(STRIKE);
    strike.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    strike.family_name = spells::SPELLFAMILY_ROGUE;
    strike.family_flags = 0x1;
    strike.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    strike.base_points = [99, 0, 0];
    strike.base_dice = [1, 0, 0];
    strike.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    strike.range_index = RANGE_30;
    strike.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut triggering = spell(TRIGGERING);
    triggering.family_name = spells::SPELLFAMILY_ROGUE;
    triggering.effect = [EFFECT_APPLY_AURA, 0, 0];
    triggering.apply_aura = [auras::AURA_ADD_TARGET_TRIGGER, 0, 0];
    triggering.effect_trigger_spell = [TRIGGERED, 0, 0];
    triggering.base_points = [99, 0, 0];
    triggering.item_type = [0x1, 0, 0];
    let events = ProbeLog::default();
    let (mut fixture, player) = cast_end_fixture(
        &strike,
        &[],
        &[triggering.clone(), self_aura(TRIGGERED, 0)],
        |player| {
            vec![
                probe_script(STRIKE, &events, move |map| {
                    vec![
                        holds(map, player, TRIGGERED),
                        holds(map, player, CAST_END_BUFF),
                    ]
                }),
                probe_script(TRIGGERED, &events, move |map| {
                    vec![holds(map, player, CAST_END_BUFF)]
                }),
            ]
        },
    );
    fixture.map().sim.aura.book.apply_passive(
        player,
        &triggering,
        [(auras::AURA_ADD_TARGET_TRIGGER, TRIGGERED), (0, 0), (0, 0)],
        Instant::now().into(),
        None,
        None,
    );
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, STRIKE, enemy, 0, None, None, true);

    assert_eq!(
        *events.lock(),
        vec![(player, vec![false]), (enemy, vec![true, true])],
        "the target trigger before the cast-end proc, both before the enemy is struck"
    );
}

/// A target-trigger aura flagged `SPELL_ATTR_EX4_CLASS_TRIGGER_ONLY_ON_TARGET` fires only on the
/// struck entry that is the aura's holder — the caster's own — never on the enemy the cast struck
/// beside it. Without the flag it fires on both. The port ignored the flag and fired on every
/// struck entry.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::ProcSpellAuraTriggers` (:7452,
/// `targetTrigger->GetTarget()->GetObjectGuid() == ihit->targetGUID`) →
/// `Spell::CanExecuteTriggersOnHit` (:7423-7432)
#[tokio::test]
async fn an_only_on_target_target_trigger_fires_only_on_its_holder() {
    const STRIKE: u32 = 90_922;
    const TRIGGERING: u32 = 90_923;
    const TRIGGERED: u32 = 90_924;
    const TARGET_UNIT: u32 = 25;
    let mut strike = spell(STRIKE);
    strike.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    strike.family_name = spells::SPELLFAMILY_ROGUE;
    strike.family_flags = 0x1;
    strike.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_DUMMY, 0];
    strike.base_points = [99, 0, 0];
    strike.base_dice = [1, 0, 0];
    strike.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    strike.range_index = RANGE_30;
    strike.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut triggered = self_aura(TRIGGERED, 0);
    triggered.implicit_target_a = [TARGET_UNIT, 0, 0];
    for only_on_target in [false, true] {
        let mut triggering = spell(TRIGGERING);
        triggering.family_name = spells::SPELLFAMILY_ROGUE;
        triggering.effect = [EFFECT_APPLY_AURA, 0, 0];
        triggering.apply_aura = [auras::AURA_ADD_TARGET_TRIGGER, 0, 0];
        triggering.effect_trigger_spell = [TRIGGERED, 0, 0];
        triggering.base_points = [99, 0, 0];
        triggering.item_type = [0x1, 0, 0];
        if only_on_target {
            triggering.attributes_ex4 |= spells::SPELL_ATTR_EX4_CLASS_TRIGGER_ONLY_ON_TARGET;
        }
        let mut fixture = dbc_rows(TestMap::new().with_spells([
            strike.clone(),
            triggering.clone(),
            triggered.clone(),
        ]));
        let player = mage(&mut fixture, &[STRIKE]);
        fixture.map().sim.aura.book.apply_passive(
            player,
            &triggering,
            [(auras::AURA_ADD_TARGET_TRIGGER, TRIGGERED), (0, 0), (0, 0)],
            Instant::now().into(),
            None,
            None,
        );
        let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

        cast_state::mark_next_cast_at_unit(fixture.map());
        cast_state::execute_cast(fixture.map(), player, STRIKE, enemy, 0, None, None, true);

        assert!(
            holds(fixture.map(), player, TRIGGERED),
            "the trigger fires on the holder's own entry (only on target: {only_on_target})"
        );
        assert_eq!(
            holds(fixture.map(), enemy, TRIGGERED),
            !only_on_target,
            "the enemy entry triggers only without the flag"
        );
    }
}

/// A channeled instant opens its channel at the end of the immediate phase, BEFORE the cast-end
/// proc and before `handle_immediate` processes its targets: the cast-end proc's spell and the
/// target struck both see the caster channelling. The port opened the channel after every target
/// was processed.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3488-3493,
/// `SendChannelStart(m_duration)`) → `Spell::cast` (:3344-3352)
#[tokio::test]
async fn a_channeled_instant_opens_its_channel_before_its_cast_end_and_its_walk() {
    const DRAIN: u32 = 90_912;
    /// A 5-second `SpellDuration.dbc` row.
    const FIVE_SECONDS: u32 = 7;
    let mut drain = spell(DRAIN);
    drain.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    drain.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    drain.base_points = [99, 0, 0];
    drain.base_dice = [1, 0, 0];
    drain.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    drain.range_index = RANGE_30;
    drain.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    drain.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    drain.duration_index = FIVE_SECONDS;
    let events = ProbeLog::default();
    let (fixture, player) = cast_end_fixture(&drain, &[], &[], |player| {
        let channelling =
            move |map: &super::MapState| vec![map.sim.cast.channels.contains_key(&player)];
        vec![
            probe_script(DRAIN, &events, channelling),
            probe_script(CAST_END_BUFF, &events, channelling),
        ]
    });
    let mut fixture = fixture.with_dbc(|dbc| {
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(FIVE_SECONDS),
                duration: 5_000,
                duration_per_level: 0,
                max_duration: 5_000,
            });
    });
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, DRAIN, enemy, 0, None, None, false);

    assert_eq!(
        *events.lock(),
        vec![(player, vec![true]), (enemy, vec![true])],
        "the channel is open for the cast-end proc and for the target struck"
    );
}

/// A struck cast starts its cooldown as it goes off — `SendSpellCooldown` ahead of `TakePower`
/// and `OnCast` — so the target it strikes sees the spell already cooling down. The port started
/// it after every target was processed.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3271-3273, `SendSpellCooldown()`)
#[tokio::test]
async fn a_struck_casts_cooldown_starts_before_its_targets_are_processed() {
    const BOLT: u32 = 90_913;
    let mut bolt = spell(BOLT);
    bolt.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    bolt.base_points = [99, 0, 0];
    bolt.base_dice = [1, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.range_index = RANGE_30;
    bolt.recovery_time = 10_000;
    bolt.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let events = ProbeLog::default();
    let (mut fixture, player) = cast_end_fixture(&bolt, &[], &[], |player| {
        vec![probe_script(BOLT, &events, move |map| {
            vec![map.sim.cooldown_state.spell.contains_key(&(player, BOLT))]
        })]
    });
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(fixture.map(), player, BOLT, enemy, 0, None, None, false);

    assert_eq!(
        *events.lock(),
        vec![(enemy, vec![true])],
        "the cooldown is running when the target is struck"
    );
}

/// A cast every unit avoided starts its cooldown as it goes off too — `SendSpellCooldown` ahead of
/// `TakePower` and `TakeReagents` — so the cooldown still reads the cast item's overrides when that
/// item is its own reagent and goes with the reagents. The port started it after the reagents were
/// taken, when the used-up item was no longer in the bags to name its overrides.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3271-3277, `SendSpellCooldown()`
/// ahead of `TakePower(); TakeReagents();`), `Spell::SendSpellCooldown` (:3515,
/// `m_CastItem->GetProto()`)
#[tokio::test]
async fn an_all_avoided_casts_cooldown_reads_its_used_up_cast_items_overrides() {
    const BOLT: u32 = 90_916;
    const CHARM: u32 = 90_917;
    let mut bolt = spell(BOLT);
    bolt.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    bolt.base_points = [99, 0, 0];
    bolt.base_dice = [1, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.range_index = RANGE_30;
    bolt.reagents[0] = (CHARM, 1);
    let mut fixture = TestMap::new().with_spells([bolt]);
    // The charm's prototype names the bolt with a 30-second cooldown of its own.
    fixture.map().sim.item_store = std::sync::Arc::new(crate::items::ItemUseStore::from_rows(
        [(
            CHARM,
            crate::items::ItemUse {
                spells: vec![crate::items::ItemUseSpell {
                    index: 0,
                    spell: BOLT,
                    charges: -1,
                    cooldown_ms: 30_000,
                    category: 0,
                    category_cooldown_ms: -1,
                    no_delay: false,
                }],
                ..crate::items::ItemUse::default()
            },
        )],
        [],
    ));
    let mage = mage(&mut fixture, &[]);
    // The cast item on its last expendable charge is one more of its own reagent: both it and a
    // second charm leave the bags with the reagents.
    let mut charm = stack(1, CHARM, 23, 1);
    charm.spell_charges = -1;
    let charm_guid = charm.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(charm);
        player.items.push(stack(2, CHARM, 24, 1));
    }
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);
    // An evading enemy answers `SPELL_MISS_EVADE`: every unit avoids the bolt.
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(enemy, Instant::now() + Duration::from_secs(10));

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(
        fixture.map(),
        mage,
        BOLT,
        enemy,
        0,
        Some(ItemCast {
            item: charm_guid,
            base_charges: -1,
        }),
        None,
        false,
    );

    assert_eq!(
        held(&mut fixture, mage, CHARM),
        (0, 0),
        "both charms went with the reagents"
    );
    assert!(
        fixture
            .map()
            .sim
            .cooldown_state
            .spell
            .contains_key(&(mage, BOLT)),
        "the charm's own cooldown started"
    );
}

/// A struck item cast spends its cast item's charge in the immediate phase, once the item targets
/// are processed and before any unit is: the target it strikes sees the charge already gone. The
/// port spent it after every target was processed.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3465-3470,
/// `TakeCastItem()` after the item targets)
#[tokio::test]
async fn a_struck_item_cast_spends_its_charge_before_its_targets_are_processed() {
    const BOLT: u32 = 90_914;
    let mut bolt = spell(BOLT);
    bolt.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    bolt.base_points = [99, 0, 0];
    bolt.base_dice = [1, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.range_index = RANGE_30;
    bolt.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut wand = stack(1, 90_915, 23, 1);
    wand.spell_charges = 3;
    let wand_guid = wand.guid;
    let events = ProbeLog::default();
    let (mut fixture, player) = cast_end_fixture(&bolt, &[], &[], |player| {
        vec![probe_script(BOLT, &events, move |map| {
            let charges = match map.sim.map.get(player) {
                Some(Entity::Player(player)) => player
                    .items
                    .iter()
                    .find(|item| item.guid == wand_guid)
                    .map(|item| item.spell_charges),
                _ => None,
            };
            vec![charges == Some(2)]
        })]
    });
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(player) {
        player.items.push(wand);
    }
    let [enemy, _] = two_enemies(&mut fixture, [5.0, -40.0]);

    cast_state::mark_next_cast_at_unit(fixture.map());
    cast_state::execute_cast(
        fixture.map(),
        player,
        BOLT,
        enemy,
        0,
        Some(ItemCast {
            item: wand_guid,
            base_charges: 3,
        }),
        None,
        false,
    );

    assert_eq!(
        *events.lock(),
        vec![(enemy, vec![true])],
        "the charge is spent when the target is struck"
    );
}

/// A triggered cast that carries a cast item (an equip proc, a weapon's on-hit spell, a nested
/// `CastSpell(…, m_CastItem)`) spends none of its charges: "not remove cast item at triggered
/// spell". Only a triggered cast at a trade slot (a completed trade's held spell) still spends one.
/// The port spent a charge for every cast carrying an item, struck or avoided.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::TakeCastItem` (:4319-4321)
#[tokio::test]
async fn a_triggered_cast_spends_no_charge_of_its_cast_item() {
    const BOLT: u32 = 90_920;
    let mut bolt = spell(BOLT);
    bolt.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    bolt.base_points = [99, 0, 0];
    bolt.base_dice = [1, 0, 0];
    bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    bolt.range_index = RANGE_30;
    bolt.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_spells([bolt]);
    let mage = mage(&mut fixture, &[]);
    let mut wand = stack(1, 90_921, 23, 1);
    wand.spell_charges = 3;
    let wand_guid = wand.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.items.push(wand);
    }
    let [struck, evader] = two_enemies(&mut fixture, [5.0, 8.0]);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(evader, Instant::now() + Duration::from_secs(10));
    let charges = |fixture: &mut TestMap| match fixture.map().sim.map.get(mage) {
        Some(Entity::Player(player)) => player
            .items
            .iter()
            .find(|item| item.guid == wand_guid)
            .map(|item| item.spell_charges),
        _ => None,
    };
    let item = Some(ItemCast {
        item: wand_guid,
        base_charges: 3,
    });

    // A struck triggered cast, then one every unit avoids.
    for enemy in [struck, evader] {
        cast_state::mark_next_cast_at_unit(fixture.map());
        cast_state::execute_cast(fixture.map(), mage, BOLT, enemy, 0, item, None, true);
    }

    let struck_health = match fixture.map().sim.map.get(struck) {
        Some(Entity::Creature(creature)) => creature.health,
        _ => 0,
    };
    assert!(struck_health < 100_000, "the triggered bolt struck");
    assert_eq!(charges(&mut fixture), Some(3), "no charge is spent");

    // The same triggered cast with a trade slot in its target block spends one.
    fixture.map().sim.cast.next_target_mask = Some(
        wire::server::spell_cast::TARGET_FLAG_UNIT
            | wire::server::spell_cast::TARGET_FLAG_TRADE_ITEM,
    );
    cast_state::execute_cast(fixture.map(), mage, BOLT, struck, 0, item, None, true);

    assert_eq!(
        charges(&mut fixture),
        Some(2),
        "a trade-slot triggered cast spends its charge"
    );
}

/// A `TRIGGERED_CHANNEL_ONLY` cast is no triggered cast: every `Spell::CheckCast` gate ahead of its
/// return holds it, the unit-target block, the "check targets" loop and `CheckRange` among them. A
/// harmful `TARGET_UNIT_ENEMY` spell goes through at an enemy in range, and is refused at anything
/// the mode refuses: the caster himself (`CanAttackSpell` answers no), or a unit past its range.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:432, only
/// `TRIGGERED_OLD_TRIGGERED` makes `m_IsTriggeredSpell`), `Spell::CheckCast` (:5068-5093, :5140-5167)
#[tokio::test]
async fn a_channel_only_cast_is_held_to_every_check_ahead_of_check_casts_return() {
    const BOLT: u32 = 90_920;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(BOLT)]));
    let helper = mage(&mut fixture, &[]);
    let [near, far] = two_enemies(&mut fixture, [10.0, 40.0]);
    let _ = fixture.drain_packets(helper);

    fixture.map().cast_channel_only(helper, BOLT, near);
    assert!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&helper)
            .is_some_and(|cast| cast.channel_only),
        "an enemy 10 yards off, in the bolt's 30, takes the cast: {:?}",
        last_failure(&mut fixture, helper)
    );
    fixture.map().sim.cast.pending.remove(&helper);
    fixture.map().sim.cooldown_state = super::cooldown_state::CooldownState::default();

    fixture.map().cast_channel_only(helper, BOLT, helper);
    assert_eq!(
        last_failure(&mut fixture, helper),
        Some(Reason::BAD_TARGETS.get()),
        "the caster is no enemy"
    );
    fixture.map().cast_channel_only(helper, BOLT, far);
    assert_eq!(
        last_failure(&mut fixture, helper),
        Some(Reason::OUT_OF_RANGE.get()),
        "and CheckRange holds for a cast that is not triggered"
    );
}

/// A 600-second `SpellDuration.dbc` row, for the channels below.
fn push_ten_minutes(dbc: &mut dbc::Dbc, id: u32) {
    dbc.spell_durations
        .rows
        .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
            id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(id),
            duration: 600_000,
            duration_per_level: 0,
            max_duration: 600_000,
        });
}

/// A `TRIGGERED_CHANNEL_ONLY` cast runs `Spell::FillTargetMap` like any other: every unit its
/// target modes gather is a `TargetInfo` with no effect left to run. A projectile's finish waits
/// for the last of them, not for its explicit target alone, and a channel names its first entry
/// that is not the caster.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3258-3266), `Spell::AddUnitTarget`
/// (:900, :964-978), `Spell::handle_delayed` (:3393-3434), `Spell::SendChannelStart` (:4209-4229,
/// :4274-4300)
#[tokio::test]
async fn a_channel_only_cast_fills_its_target_map() {
    const VOLLEY: u32 = 90_921;
    const BEAM: u32 = 90_922;
    /// `TARGET_LOCATION_CASTER_SRC`.
    const TARGET_LOCATION_CASTER_SRC: u32 = 22;
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
    const ENEMY_AOE_AT_SRC: u32 = 15;
    const RADIUS_60: u32 = 9;
    const TEN_MINUTES: u32 = 6;
    let area = |id: u32| {
        let mut area = spell(id);
        area.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        area.base_points = [99, 0, 0];
        area.base_dice = [1, 0, 0];
        area.implicit_target_a = [TARGET_LOCATION_CASTER_SRC, 0, 0];
        area.implicit_target_b = [ENEMY_AOE_AT_SRC, 0, 0];
        area.radius_index = [RADIUS_60, 0, 0];
        area.casting_time_index = CAST_INSTANT;
        area
    };
    let mut volley = area(VOLLEY);
    volley.speed = 20.0;
    let mut beam = area(BEAM);
    beam.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    beam.duration_index = TEN_MINUTES;
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let mut fixture = TestMap::new()
        .with_spells([volley, beam])
        .with_spell_scripts([(
            VOLLEY,
            Box::new(MissAndFinishRecorder {
                misses: std::sync::Arc::new(parking_lot::Mutex::new(Vec::new())),
                finishes: std::sync::Arc::clone(&finishes),
            }) as Box<dyn crate::scripts::SpellScript>,
        )])
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_INSTANT, 0);
            dbc.push_spell_radius(RADIUS_60, 60.0);
            push_ten_minutes(dbc, TEN_MINUTES);
        });
    let helper = mage(&mut fixture, &[]);
    let [near, far] = two_enemies(&mut fixture, [10.0, 40.0]);
    let _ = fixture.drain_packets(helper);

    fixture.map().cast_channel_only(helper, VOLLEY, helper);
    let launched = Instant::now();
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(1000));
    assert_eq!(
        *finishes.lock(),
        0,
        "the enemy 40 yards off is two seconds out, the one 10 yards off half a second"
    );
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(2500));
    assert_eq!(*finishes.lock(), 1, "the last entry reached finishes it");
    assert_eq!(
        [near, far].map(|unit| fixture.map().sim.map.get(unit).map(Entity::health)),
        [Some(100_000); 2],
        "and neither took anything"
    );

    fixture.map().cast_channel_only(helper, BEAM, helper);
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .channels
            .get(&helper)
            .map(|channel| channel.target),
        Some(near),
        "the channel names its first entry that is not the caster"
    );
}

/// `Spell::FillTargetMap`'s failures and rewrites hold for a `TRIGGERED_CHANNEL_ONLY` cast. An
/// all-or-nothing spell with an empty target list fails `SPELL_FAILED_BAD_TARGETS` before anything
/// is paid, and one whose explicit target avoided it has its duration cut to zero and opens no
/// channel, though the cast went off and was paid for.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-776),
/// `Spell::FillTargetMap` (:705-718), `Spell::cast` (:3260-3266), `Spell::_handle_immediate_phase`
/// (:3489-3493)
#[tokio::test]
async fn a_channel_only_casts_target_map_can_fail_it_or_cut_its_channel() {
    const RITE: u32 = 90_923;
    const TEN_MINUTES: u32 = 6;
    /// `CreatureType` 6 (undead) as a `TargetCreatureType` mask bit.
    const UNDEAD_MASK: u32 = 1 << 5;
    const CREATURE_TYPE_UNDEAD: u8 = 6;
    const CREATURE_TYPE_HUMANOID: u8 = 7;
    let mut rite = nuke(RITE);
    rite.casting_time_index = CAST_INSTANT;
    rite.attributes_ex =
        spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS | spells::SPELL_ATTR_EX_IS_CHANNELED;
    rite.duration_index = TEN_MINUTES;
    rite.target_creature_type = UNDEAD_MASK;
    let mut fixture = TestMap::new().with_spells([rite]).with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_INSTANT, 0);
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        push_ten_minutes(dbc, TEN_MINUTES);
    });
    let helper = mage(&mut fixture, &[]);
    let [enemy, _] = two_enemies(&mut fixture, [10.0, -40.0]);
    let set_type = |fixture: &mut TestMap, kind: u8| {
        if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(enemy) {
            creature.creature_type = kind;
        }
    };
    let go_off = |fixture: &mut TestMap| {
        fixture.map().sim.cast.next_channel_only = true;
        cast_state::mark_next_cast_at_unit(fixture.map());
        cast_state::execute_cast(fixture.map(), helper, RITE, enemy, 100, None, None, false);
    };
    let _ = fixture.drain_packets(helper);

    // The unit's type no longer fits as the bar runs out, so `CheckTarget` strikes it off.
    set_type(&mut fixture, CREATURE_TYPE_HUMANOID);
    go_off(&mut fixture);
    assert_eq!(
        last_failure(&mut fixture, helper),
        Some(Reason::BAD_TARGETS.get()),
        "the empty unit list fails the channel-only cast"
    );
    assert_eq!(mana(&mut fixture, helper), 1000, "before anything is paid");

    set_type(&mut fixture, CREATURE_TYPE_UNDEAD);
    fixture
        .map()
        .sim
        .melee
        .evade_timer
        .insert(enemy, Instant::now() + Duration::from_secs(60));
    go_off(&mut fixture);
    assert!(
        !fixture.map().sim.cast.channels.contains_key(&helper),
        "the evading all-or-nothing target leaves the channel no duration"
    );
    assert_eq!(
        mana(&mut fixture, helper),
        900,
        "but the cast went off and was paid"
    );
}

/// What the port's `begin_cast` adds to `CheckCast` stays out of a `TRIGGERED_CHANNEL_ONLY` cast.
/// `CasterAuraState` is never tested at a cast, and a cast already running does not refuse a new
/// one: `Spell::Prepare` takes the slot and the old cast is interrupted. A ritual helper who clicks
/// the portal mid-cast channels; the cast in his hands stops.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072),
/// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell`, and
/// `UPSTREAM_BUGS.md` (A new channel breaks the generic cast only when an auto-repeat runs)
#[tokio::test]
async fn a_channel_only_cast_takes_over_from_a_running_cast() {
    const RITE: u32 = 90_925;
    const BOLT: u32 = 90_926;
    /// `AURA_STATE_DEFENSE`, which no caster here holds.
    const AURA_STATE_DEFENSE: u8 = 1;
    let mut rite = self_aura(RITE, 0);
    rite.casting_time_index = CAST_3S;
    rite.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    rite.caster_aura_state = AURA_STATE_DEFENSE;
    let mut fixture = dbc_rows(TestMap::new().with_spells([rite, nuke(BOLT)]));
    let helper = mage(&mut fixture, &[BOLT]);
    let [enemy, _] = two_enemies(&mut fixture, [10.0, -40.0]);
    assert!(cast(&mut fixture, helper, BOLT, Some(enemy)));
    let _ = fixture.drain_packets(helper);

    fixture.map().cast_channel_only(helper, RITE, helper);

    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&helper)
            .map(|cast| cast.spell),
        Some(RITE),
        "the helper's cast gave way to the channel-only cast: {:?}",
        last_failure(&mut fixture, helper)
    );
    assert_eq!(
        last_failure(&mut fixture, helper),
        Some(Reason::INTERRUPTED.get()),
        "and the bolt was interrupted"
    );
}

/// A `TRIGGERED_CHANNEL_ONLY` cast is cast like any other once its effects are masked out: it
/// raises the cast-end proc. A projectile-speed one that opens no channel goes
/// `SPELL_STATE_TRAVELING`, so its `Spell::finish(true)` runs from `handle_delayed` once its
/// (masked-out, executionless) target entry is reached, not as it goes off. The port raised no cast-end proc for it and finished it at
/// once.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3296-3341, the delayed arm's
/// `SPELL_STATE_TRAVELING` and `PROC_EX_CAST_END`; :3343-3349 the immediate arm's),
/// `Spell::handle_delayed` (:3427-3434), `Spell::IsDelayedSpell` (:7412-7415)
#[tokio::test]
async fn a_channel_only_cast_raises_its_cast_end_and_a_delayed_one_finishes_later() {
    const RITE: u32 = 90_918;
    const FLIGHT: u32 = 90_919;
    // Harmful shapes, so the caster's cast-end proc (a harmful-spell proc) hears them.
    let harmful = |id: u32| {
        let mut harmful = spell(id);
        harmful.dmg_class = spells::DAMAGE_CLASS_MAGIC;
        harmful.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        harmful.base_points = [99, 0, 0];
        harmful.base_dice = [1, 0, 0];
        harmful.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        harmful.range_index = RANGE_30;
        harmful
    };
    let rite = harmful(RITE);
    let mut flight = harmful(FLIGHT);
    flight.speed = 20.0;
    let finishes = std::sync::Arc::new(parking_lot::Mutex::new(0));
    let recorder = |finishes: &std::sync::Arc<parking_lot::Mutex<u32>>| {
        Box::new(MissAndFinishRecorder {
            misses: std::sync::Arc::new(parking_lot::Mutex::new(Vec::new())),
            finishes: std::sync::Arc::clone(finishes),
        }) as Box<dyn crate::scripts::SpellScript>
    };
    let (mut fixture, helper) = cast_end_fixture(&rite, &[], &[flight], |_| {
        vec![(RITE, recorder(&finishes)), (FLIGHT, recorder(&finishes))]
    });
    let [enemy, _] = two_enemies(&mut fixture, [10.0, -40.0]);

    // The channel-only cast as it goes off (the helper's bar, run elsewhere, has completed).
    let go_off = |fixture: &mut TestMap, spell: u32| {
        fixture.map().sim.cast.next_channel_only = true;
        cast_state::mark_next_cast_at_unit(fixture.map());
        cast_state::execute_cast(fixture.map(), helper, spell, enemy, 0, None, None, true);
    };
    go_off(&mut fixture, RITE);
    assert!(
        has_aura(&mut fixture, helper, CAST_END_BUFF),
        "the channel-only cast raised its cast-end proc"
    );
    assert_eq!(*finishes.lock(), 1, "and, opening no channel, finished");

    aura_state::remove_aura(fixture.map(), helper, CAST_END_BUFF);
    go_off(&mut fixture, FLIGHT);
    assert!(
        has_aura(&mut fixture, helper, CAST_END_BUFF),
        "the delayed one raised its cast-end proc too"
    );
    assert_eq!(*finishes.lock(), 1, "but it is travelling, not finished");

    // 10 yards at 20 yards a second: the masked-out entry is reached half a second on.
    let launched = Instant::now();
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(200));
    assert_eq!(*finishes.lock(), 1, "still travelling to its target");
    fixture
        .map()
        .land_traveling_spells(launched + Duration::from_millis(1000));
    assert_eq!(
        *finishes.lock(),
        2,
        "the spell update after its arrival finishes it"
    );
    assert_eq!(
        fixture.map().sim.map.get(enemy).map(Entity::health),
        Some(100_000),
        "and it landed nothing"
    );
}

/// `SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE`: a cast every listed unit answers immune to fails
/// `SPELL_FAILED_IMMUNE` as its target map is built, so it pays nothing, starts no cooldown, sends
/// no `SMSG_SPELL_GO`, leaves the swing timers alone and engages nobody. The same spell at a unit
/// that is not immune goes off, and so does an unflagged spell at the immune one.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:685-702), `Spell::cast`
/// (:3260-3266)
#[tokio::test]
async fn a_cast_every_target_is_immune_to_fails_immune_when_its_spell_says_so() {
    const WARDED: u32 = 9_980;
    const PLAIN: u32 = 9_981;
    const COST: u32 = 50;
    /// `SPELL_SCHOOL_FIRE`.
    const SCHOOL_FIRE: u8 = 2;
    let mut warded = nuke(WARDED);
    warded.school = SCHOOL_FIRE;
    warded.attributes_ex2 = spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE;
    warded.attributes_ex3 = spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    warded.recovery_time = 10_000;
    let mut plain = warded.clone();
    plain.id = PLAIN;
    plain.attributes_ex2 = 0;
    let mut fixture = dbc_rows(TestMap::new().with_spells([warded, plain]));
    let caster = mage(&mut fixture, &[]);
    let spawn = |fixture: &mut TestMap, entry: u32| {
        fixture.spawn_creature(|creature| {
            creature.entry = entry;
            creature.faction = 21;
            creature.max_health = 5_000;
            creature.health = 5_000;
            creature.position.x = 3.0;
        })
    };
    let immune = spawn(&mut fixture, 900);
    let open = spawn(&mut fixture, 901);
    fixture.map().sim.school_immunities = std::sync::Arc::new(std::collections::HashMap::from([(
        immune.entry(),
        1_u32 << SCHOOL_FIRE,
    )]));
    let _ = fixture.drain_packets(caster);

    let go = |fixture: &mut TestMap, spell: u32, target: ObjectGuid| {
        cast_state::execute_cast_reporting(
            fixture.map(),
            caster,
            spell,
            target,
            COST,
            None,
            None,
            false,
        )
    };

    assert!(!go(&mut fixture, WARDED, immune), "the map ended the cast");
    let opcodes = fixture.sent_opcodes(caster);
    assert!(
        !opcodes.contains(&wire::SMSG_SPELL_GO),
        "a failed cast never goes off: {opcodes:?}"
    );
    go(&mut fixture, WARDED, immune);
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::IMMUNE.get()),
        "the caster hears why"
    );
    assert_eq!(mana(&mut fixture, caster), 1000, "nothing is paid");
    assert!(
        !fixture
            .map()
            .sim
            .cooldown_state
            .on_cooldown(caster, WARDED, 0, Instant::now()),
        "no cooldown starts"
    );
    assert!(
        !fixture.map().sim.melee.state.contains_key(&immune),
        "nobody is engaged"
    );

    // Control: the unflagged spell goes off at the same unit, listing it immune...
    assert!(
        go(&mut fixture, PLAIN, immune),
        "an unflagged spell goes off at an immune unit"
    );
    assert_eq!(mana(&mut fixture, caster), 950, "and pays");
    // ...and so does the flagged one at a unit that is not immune.
    assert!(
        go(&mut fixture, WARDED, open),
        "the flagged spell goes off at a unit it can reach"
    );
    assert!(
        fixture.map().sim.map.get(open).map_or(0, Entity::health) < 5_000,
        "and lands"
    );
}

/// A caster entry the partial-application mask stripped of every effect is still an entry of its
/// own: `AddUnitTarget` lists it with an empty `effectMask`, rolled like any other. It takes nothing,
/// but a cast at an immune unit does not count as all-immune while that entry was not, and the GO
/// lists it by its roll. Immune itself, the cast fails.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:900, :946),
/// `Spell::FillTargetMap` (:685-702), `Spell::DoAllEffectOnTarget` (:1167), `Spell::CheckCast`'s
/// `partialApplication` lambda (:5174-5183)
#[tokio::test]
async fn a_stripped_caster_entry_still_counts_toward_all_targets_immune() {
    const WARDED: u32 = 9_985;
    const FORBEARANCE: u32 = 9_986;
    /// `MECHANIC_INVULNERABILITY`.
    const MECHANIC: u32 = 25;
    /// `SPELL_AURA_MECHANIC_IMMUNITY`.
    const MECHANIC_IMMUNITY: u32 = 77;
    /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_EFFECT_SCHOOL_DAMAGE`.
    const APPLY_AURA: i32 = 6;
    const SCHOOL_DAMAGE: i32 = 2;
    /// `SPELL_SCHOOL_FIRE`.
    const SCHOOL_FIRE: u8 = 2;
    let mut warded = nuke(WARDED);
    warded.school = SCHOOL_FIRE;
    warded.mechanic = MECHANIC;
    warded.effect = [APPLY_AURA, SCHOOL_DAMAGE, 0];
    warded.apply_aura = [auras::AURA_MOD_DISARM, 0, 0];
    warded.implicit_target_a = [spells::TARGET_UNIT_CASTER, 6, 0];
    warded.base_points = [0, 100, 0];
    warded.attributes_ex2 = spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE;
    warded.attributes_ex3 = spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut forbearance = self_aura(FORBEARANCE, 0);
    forbearance.apply_aura = [MECHANIC_IMMUNITY, 0, 0];
    forbearance.misc_value = [25, 0, 0];
    let mut fixture = dbc_rows(TestMap::new().with_spells([warded, forbearance.clone()]));
    let caster = mage(&mut fixture, &[]);
    let immune = fixture.spawn_creature(|creature| {
        creature.entry = 900;
        creature.faction = 21;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.position.x = 3.0;
    });
    fixture.map().sim.school_immunities = std::sync::Arc::new(std::collections::HashMap::from([(
        immune.entry(),
        1_u32 << SCHOOL_FIRE,
    )]));
    let _ = fixture.drain_packets(caster);
    let go = |fixture: &mut TestMap| {
        cast_state::execute_cast_reporting(
            fixture.map(),
            caster,
            WARDED,
            immune,
            0,
            None,
            None,
            false,
        )
    };

    assert!(go(&mut fixture), "the caster's entry was no immunity");
    assert!(
        !has_aura(&mut fixture, caster, WARDED),
        "the stripped effect never lands"
    );
    let own: Vec<u8> = std::iter::once(1)
        .chain(caster.raw().to_le_bytes())
        .chain([1])
        .collect();
    let packets = fixture.drain_packets(caster);
    assert!(
        packets.iter().any(|packet| {
            matches!(packet, Outgoing::Packet { opcode, body }
                if *opcode == wire::SMSG_SPELL_GO
                    && body.windows(own.len()).any(|window| window == own.as_slice()))
        }),
        "the GO lists the entry as struck, the one hit before the immune unit's miss"
    );

    fixture.map().sim.aura.book.apply(
        &auras::Application {
            effect_mask: spells::ALL_EFFECTS,
            target: caster,
            caster,
            spell: &forbearance,
            positive: false,
            duration_ms: 60_000,
            rolled: [(MECHANIC_IMMUNITY, MECHANIC), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        Instant::now().into_std(),
    );

    assert!(!go(&mut fixture), "every entry is immune now");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::IMMUNE.get())
    );
}

/// The caster's own entry counts: Divine Shield (a `TARGET_UNIT_CASTER` buff carrying the
/// attribute) under an aura immune to its mechanic fails `SPELL_FAILED_IMMUNE` instead of going off
/// at a caster it cannot land on. A channel-only cast fills the same target map and fails with it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:685-702), the caster's
/// `TargetInfo` from `Spell::AddUnitTarget` (:946)
#[tokio::test]
async fn the_casters_own_entry_counts_toward_all_targets_immune() {
    const SHIELD: u32 = 9_982;
    const FORBEARANCE: u32 = 9_983;
    const RITE: u32 = 9_984;
    /// `MECHANIC_INVULNERABILITY`.
    const MECHANIC: u32 = 25;
    /// `SPELL_AURA_MECHANIC_IMMUNITY`.
    const MECHANIC_IMMUNITY: u32 = 77;
    /// `SPELL_SCHOOL_FIRE`.
    const SCHOOL_FIRE: u8 = 2;
    let mut shield = self_aura(SHIELD, 0);
    shield.mechanic = MECHANIC;
    shield.attributes_ex2 = spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE;
    let mut forbearance = self_aura(FORBEARANCE, 0);
    forbearance.apply_aura = [MECHANIC_IMMUNITY, 0, 0];
    forbearance.misc_value = [25, 0, 0];
    let mut rite = nuke(RITE);
    rite.casting_time_index = 0;
    rite.school = SCHOOL_FIRE;
    rite.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    rite.attributes_ex2 = spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE;
    rite.attributes_ex3 = spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    rite.duration_index = 6;
    let mut fixture = TestMap::new()
        .with_spells([shield, forbearance.clone(), rite])
        .with_dbc(|dbc| {
            dbc.push_spell_range(RANGE_30, 0.0, 30.0);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(6),
                    duration: 600_000,
                    duration_per_level: 0,
                    max_duration: 600_000,
                },
            );
        });
    let caster = mage(&mut fixture, &[]);
    fixture.map().sim.aura.book.apply(
        &auras::Application {
            effect_mask: spells::ALL_EFFECTS,
            target: caster,
            caster,
            spell: &forbearance,
            positive: false,
            duration_ms: 60_000,
            rolled: [(MECHANIC_IMMUNITY, MECHANIC), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        std::time::Instant::now(),
    );
    let immune = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.position.x = 3.0;
    });
    fixture.map().sim.school_immunities = std::sync::Arc::new(std::collections::HashMap::from([(
        immune.entry(),
        1_u32 << SCHOOL_FIRE,
    )]));
    let _ = fixture.drain_packets(caster);

    let went_off = cast_state::execute_cast_reporting(
        fixture.map(),
        caster,
        SHIELD,
        caster,
        0,
        None,
        None,
        false,
    );

    assert!(!went_off, "the target map finished the cast");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::IMMUNE.get())
    );
    assert!(
        !has_aura(&mut fixture, caster, SHIELD),
        "the shield is not up"
    );

    fixture.map().cast_channel_only(caster, RITE, immune);

    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::IMMUNE.get()),
        "a channel-only cast fails its target map like any other"
    );
    assert!(
        !fixture.map().sim.cast.channels.contains_key(&caster),
        "and opens no channel"
    );
    assert_eq!(mana(&mut fixture, caster), 1000, "and pays nothing");
}

/// Whether `who` carries `UNIT_FLAG_PVP`, and the 5-minute timer `Player::UpdatePvP(true)` leaves.
fn pvp_state(fixture: &mut TestMap, who: ObjectGuid) -> (bool, u32) {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(player)) => (
            player.unit_flags & crate::entities::UNIT_FLAG_PVP != 0,
            player.pvp.timer_pvp_ms,
        ),
        _ => (false, 0),
    }
}

/// A spell's listed units flag its player caster: a unit whose beneficiary is another PvP-flagged
/// player, a duel opponent aside, makes him `UpdatePvP(true)` and costs him his
/// `AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS` auras, as the list is built — so a helpful spell does
/// it, a pet stands for its owner, and a cast its target map then fails has still done it. A
/// listed unit owned by no flagged player, and his own, do nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:755-765) over
/// classic/src/game/Entities/Unit.cpp `Unit::GetBeneficiaryPlayer` (:6488-6494) and
/// classic/src/game/Entities/Player.cpp `Player::UpdatePvP` (:17733-17756)
#[tokio::test]
async fn listing_a_flagged_players_unit_flags_the_caster() {
    const MEND: u32 = 900_050;
    const FRAIL: u32 = 900_051;
    const CANCELLED: u32 = 900_052;
    const PVP_ACTIVE_CANCELS: u32 = 0x0080_0000;
    let mut frail = marker(FRAIL, TARGET_UNIT_FRIEND, 0);
    frail.attributes_ex2 = spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE;
    frail.school = 2;
    let mut fixture = friendly_players(TestMap::new().with_spells([
        marker(MEND, TARGET_UNIT_FRIEND, 0),
        frail,
        self_aura(CANCELLED, PVP_ACTIVE_CANCELS),
    ]));
    let healer = fixture.spawn_player(|player| player.race = 1);
    let flagged = fixture.spawn_player(|player| {
        player.race = 1;
        player.unit_flags |= crate::entities::UNIT_FLAG_PVP;
    });
    let unflagged = fixture.spawn_player(|player| player.race = 1);
    cast_state::execute_cast(
        fixture.map(),
        healer,
        CANCELLED,
        healer,
        0,
        None,
        None,
        true,
    );
    assert!(has_aura(&mut fixture, healer, CANCELLED), "the aura is up");

    // Arrange's control: his own unit and a friend who is not flagged do nothing.
    cast_state::execute_cast(fixture.map(), healer, MEND, healer, 0, None, None, true);
    cast_state::execute_cast(fixture.map(), healer, MEND, unflagged, 0, None, None, true);
    assert_eq!(pvp_state(&mut fixture, healer), (false, 0));
    assert!(has_aura(&mut fixture, healer, CANCELLED));

    // Act: he mends the flagged friend.
    cast_state::execute_cast(fixture.map(), healer, MEND, flagged, 0, None, None, true);

    assert_eq!(
        pvp_state(&mut fixture, healer),
        (true, 300_000),
        "the caster is flagged, on the 5-minute timer"
    );
    assert!(
        !has_aura(&mut fixture, healer, CANCELLED),
        "and his PvP-cancelled auras are gone"
    );
    assert_eq!(
        pvp_state(&mut fixture, flagged).1,
        0,
        "the friend's own timer is not touched"
    );

    // A pet stands for its owner.
    let helper = fixture.spawn_player(|player| player.race = 1);
    let pet = fixture.spawn_creature(|creature| {
        creature.faction = 1;
        creature.max_health = 1000;
        creature.health = 1000;
    });
    super::lifecycle_tests::tame(&mut fixture, flagged, pet, 60);
    cast_state::execute_cast(fixture.map(), helper, MEND, pet, 0, None, None, true);
    assert_eq!(
        pvp_state(&mut fixture, helper),
        (true, 300_000),
        "a flagged player's pet flags the caster too"
    );

    // A cast its target map then fails has already flagged.
    let immune_caster = fixture.spawn_player(|player| player.race = 1);
    fixture.map().sim.school_immunities =
        std::sync::Arc::new(std::collections::HashMap::from([(pet.entry(), 1_u32 << 2)]));
    let went_off = cast_state::execute_cast_reporting(
        fixture.map(),
        immune_caster,
        FRAIL,
        pet,
        0,
        None,
        None,
        true,
    );
    assert!(!went_off, "every target is immune: the cast fails");
    assert_eq!(
        pvp_state(&mut fixture, immune_caster),
        (true, 300_000),
        "but the list was built before it did"
    );
}

/// A duel opponent's flag does not flag his opponent: `IsInDuelWith` spares the list.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:760)
#[tokio::test]
async fn a_duel_opponents_flag_does_not_flag_the_caster() {
    const STRIKE: u32 = 900_054;
    let mut fixture = friendly_players(TestMap::new().with_spells([marker(
        STRIKE,
        TARGET_UNIT_ENEMY,
        spells::SPELL_ATTR_EX3_NO_AVOIDANCE,
    )]));
    let caster = fixture.spawn_player(|player| player.race = 1);
    let opponent = fixture.spawn_player(|player| {
        player.race = 1;
        player.unit_flags |= crate::entities::UNIT_FLAG_PVP;
    });
    fixture.map().sim.interactions.duels.insert(
        caster,
        crate::world::interaction_state::Duel {
            initiator: caster,
            opponent,
            arbiter: ObjectGuid::from_high_counter(shared::HighGuid::GameObject, 99),
            arbiter_pos: crate::entities::Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            start_timer: None,
            started: true,
            out_of_bound: std::collections::HashMap::new(),
            arbiter_placed: false,
        },
    );

    cast_state::execute_cast(fixture.map(), caster, STRIKE, opponent, 0, None, None, true);

    assert!(
        has_aura(&mut fixture, opponent, STRIKE),
        "the opponent is listed"
    );
    assert_eq!(pvp_state(&mut fixture, caster), (false, 0));
}

/// A running player cast refuses nobody's server cast: `Unit::CastSpell` asks no "is casting"
/// question, and `Spell::Prepare` takes the slot by interrupting what holds it, once the cast has
/// passed its checks. So an instant one goes off and a timed one takes the bar, each breaking the
/// cast there; one its checks refuse leaves that cast alone; an on-next-swing spell fills a slot of
/// its own and breaks nothing. A `DoCastSpellIfCan` cast (the charmed player's volley, a server
/// cast that is not raw) still waits its turn, and one carrying
/// `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL` goes off beside the bar.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072), `Spell::GetCurrentContainer`
/// (:6925-6934), classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4217-4226),
/// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan` (:178-179)
#[tokio::test]
async fn a_server_cast_takes_the_slot_a_players_running_cast_holds() {
    const BOLT: u32 = 900_060;
    const LONG_BOLT: u32 = 900_061;
    const QUICK: u32 = 900_062;
    const STEALTHED: u32 = 900_063;
    const STRIKE: u32 = 900_064;
    let on_bar = |fixture: &mut TestMap, caster: ObjectGuid| {
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell)
    };
    let mut stealthed = self_aura(STEALTHED, 0);
    stealthed.attributes = spells::SPELL_ATTR_ONLY_STEALTHED;
    let mut strike = self_aura(STRIKE, 0);
    strike.attributes = 0x400;
    let mut fixture = dbc_rows(TestMap::new().with_spells([
        nuke(BOLT),
        nuke(LONG_BOLT),
        self_aura(QUICK, 0),
        stealthed,
        strike,
    ]));
    let caster = mage(&mut fixture, &[BOLT]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    assert_eq!(on_bar(&mut fixture, caster), Some(BOLT));

    // Refused by its own checks, it interrupts nothing.
    fixture.map().cast_untriggered(caster, STEALTHED, caster);
    assert_eq!(
        on_bar(&mut fixture, caster),
        Some(BOLT),
        "the failed cast never reached Spell::Prepare"
    );
    // Another slot's spell leaves the bar be.
    fixture.map().cast_untriggered(caster, STRIKE, caster);
    assert_eq!(
        on_bar(&mut fixture, caster),
        Some(BOLT),
        "an on-next-swing spell takes the melee slot"
    );
    // A `DoCastSpellIfCan`: a server cast, but not a raw one.
    let _ = fixture.drain_packets(caster);
    fixture.map().sim.cast.next_server_cast = true;
    assert!(!cast(&mut fixture, caster, QUICK, Some(caster)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "the volley waits its turn, and says nothing of it"
    );
    assert_eq!(on_bar(&mut fixture, caster), Some(BOLT));
    // A cast that takes no slot goes off beside it.
    fixture.map().sim.cast.next_ignore_current_cast = true;
    fixture.map().cast_untriggered(caster, QUICK, caster);
    assert!(has_aura(&mut fixture, caster, QUICK), "the cast goes off");
    assert_eq!(on_bar(&mut fixture, caster), Some(BOLT), "beside the bar");
    aura_state::remove_aura(fixture.map(), caster, QUICK);
    let _ = fixture.drain_packets(caster);

    // The instant raw cast goes off and breaks the bar.
    fixture.map().cast_untriggered(caster, QUICK, caster);

    assert!(has_aura(&mut fixture, caster, QUICK), "the cast goes off");
    assert_eq!(
        on_bar(&mut fixture, caster),
        None,
        "the running cast is gone"
    );
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::INTERRUPTED.get()),
        "and told as interrupted, not refused in progress"
    );

    // The timed raw cast takes the bar.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    fixture.map().cast_untriggered(caster, LONG_BOLT, foe);
    assert_eq!(on_bar(&mut fixture, caster), Some(LONG_BOLT));
}

/// A client's own cast is a `new Spell` of its own: nothing refuses it for the cast running. A
/// cast the client sends mid-bar takes the bar, the running one told it was interrupted and no
/// `SPELL_IN_PROGRESS` said, and a spell allowed while casting goes off beside it. A bot's brain
/// waits out its own cast instead, and silently.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
/// (:389-391), classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072), `Spell::Spell`
/// (:469), classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp `PlayerbotAI::UpdateAI` (:360)
#[tokio::test]
async fn a_clients_cast_takes_the_bar_where_a_bots_waits() {
    const BOLT: u32 = 900_070;
    const LONG_BOLT: u32 = 900_071;
    const SEAL: u32 = 900_072;
    let on_bar = |fixture: &mut TestMap, caster: ObjectGuid| {
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell)
    };
    let mut seal = self_aura(SEAL, 0);
    seal.attributes_ex4 = 0x80;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(BOLT), nuke(LONG_BOLT), seal]));
    let caster = mage(&mut fixture, &[BOLT, LONG_BOLT, SEAL]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    let _ = fixture.drain_packets(caster);

    // Beside the bar: it takes no slot.
    assert!(cast(&mut fixture, caster, SEAL, Some(caster)));
    assert!(has_aura(&mut fixture, caster, SEAL), "the seal went off");
    assert_eq!(on_bar(&mut fixture, caster), Some(BOLT), "beside the bar");
    assert_eq!(last_failure(&mut fixture, caster), None);

    // Mid-bar: it takes the bar.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, LONG_BOLT, Some(foe)));
    assert_eq!(on_bar(&mut fixture, caster), Some(LONG_BOLT));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::INTERRUPTED.get()),
        "the old cast was interrupted, the new one not refused"
    );

    // A bot's brain does not.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.is_bot = true;
    }
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(!cast(&mut fixture, caster, BOLT, Some(foe)));
    assert_eq!(on_bar(&mut fixture, caster), Some(LONG_BOLT));
    assert_eq!(last_failure(&mut fixture, caster), None, "and says nothing");
}

/// A timed cast that takes no slot runs beside the bar, a `Spell` event of its own. It breaks
/// nothing and nothing that breaks the bar reaches it: the interrupted bar leaves it running, and
/// it lands when its own time is up. Moving cancels it, for a spell moving interrupts, its unit
/// target dying cancels it, and a stun that came after it started stops it at its `CheckCast`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072), `Spell::update`
/// (:3528-3566), `Spell::cast` (:3197-3206), `Spell::CheckCast` (:5151-5160)
#[tokio::test]
async fn a_timed_cast_that_takes_no_slot_runs_beside_the_bar() {
    const BOLT: u32 = 900_073;
    const BESIDE: u32 = 900_074;
    const WALKED: u32 = 900_075;
    let beside = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .beside_casts
            .iter()
            .map(|(_, cast)| cast.spell)
            .collect::<Vec<u32>>()
    };
    let mut timed = self_aura(BESIDE, 0);
    timed.casting_time_index = CAST_3S;
    let mut walked = nuke(WALKED);
    walked.interrupt_flags = spells::SPELL_INTERRUPT_FLAG_MOVEMENT;
    walked.mana_cost = 0;
    let mut fixture = dbc_rows(TestMap::new().with_spells([nuke(BOLT), timed, walked]));
    let caster = mage(&mut fixture, &[BOLT]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 50_000;
        creature.health = 50_000;
        creature.position.x = 5.0;
    });
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    let _ = fixture.drain_packets(caster);

    fixture.map().sim.cast.next_ignore_current_cast = true;
    fixture.map().sim.cast.next_ignore_gcd = true;
    fixture.map().cast_untriggered(caster, BESIDE, caster);
    assert_eq!(
        last_failure(&mut fixture, caster),
        None,
        "no refusal, no interrupt"
    );
    assert_eq!(beside(&mut fixture), vec![BESIDE], "it runs beside the bar");
    assert!(
        fixture.map().sim.cast.pending.contains_key(&caster),
        "which stands"
    );

    // The bar's own interrupt stays on the bar.
    fixture.map().interrupt_non_melee_spells(caster);
    assert!(!fixture.map().sim.cast.pending.contains_key(&caster));
    assert_eq!(beside(&mut fixture), vec![BESIDE], "nothing reached it");

    complete(&mut fixture, start + Duration::from_secs(1));
    assert_eq!(beside(&mut fixture), vec![BESIDE], "not yet");
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(beside(&mut fixture).is_empty());
    assert!(has_aura(&mut fixture, caster, BESIDE), "it lands on time");
    aura_state::remove_aura(fixture.map(), caster, BESIDE);

    // Moving cancels the one moving interrupts, and frees the cast's global cooldown.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    fixture.map().sim.cast.next_ignore_current_cast = true;
    fixture.map().cast_untriggered(caster, WALKED, foe);
    let _ = fixture.drain_packets(caster);
    fixture.map().cancel_moved_beside_casts(caster);
    assert!(beside(&mut fixture).is_empty(), "the step cancelled it");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::INTERRUPTED.get())
    );

    // Its target gone, it is cancelled.
    fixture.map().sim.cast.next_ignore_current_cast = true;
    fixture.map().cast_untriggered(caster, WALKED, foe);
    let _ = fixture.drain_packets(caster);
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
        creature.health = 0;
    }
    complete(&mut fixture, start + Duration::from_secs(5));
    assert!(beside(&mut fixture).is_empty());
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::INTERRUPTED.get())
    );
}

/// A stun does not interrupt a cast no slot holds; it stops it when its time is up.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::InterruptNonMeleeSpells` (:4384-4397, the
/// slots alone), classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151-5160),
/// `Spell::CheckCasterAuras` (:6083-6099)
#[tokio::test]
async fn a_cast_beside_the_bar_stops_on_a_stun_at_its_own_check() {
    const BESIDE: u32 = 900_076;
    const STUN: u32 = 900_077;
    let mut timed = self_aura(BESIDE, 0);
    timed.casting_time_index = CAST_3S;
    let mut stun = self_aura(STUN, 0);
    stun.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
    let mut fixture = dbc_rows(TestMap::new().with_spells([timed, stun.clone()]));
    let caster = mage(&mut fixture, &[]);
    let start = Instant::now();
    fixture.map().sim.cast.next_ignore_current_cast = true;
    fixture.map().cast_untriggered(caster, BESIDE, caster);
    fixture.map().sim.aura.book.apply(
        &auras::Application {
            effect_mask: spells::ALL_EFFECTS,
            target: caster,
            caster,
            spell: &stun,
            positive: false,
            duration_ms: 60_000,
            rolled: [(auras::AURA_MOD_STUN, 0), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        start.into_std(),
    );
    let _ = fixture.drain_packets(caster);

    complete(&mut fixture, start + Duration::from_secs(4));

    assert!(!has_aura(&mut fixture, caster, BESIDE), "it never lands");
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::STUNNED.get())
    );
}

/// A creature's script runs a timed cast that takes no slot beside its running cast too, where an
/// AI cast still waits and a raw cast of a generic spell takes the bar.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072),
/// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan` (:178-179)
#[tokio::test]
async fn a_creature_runs_a_timed_cast_that_takes_no_slot_beside_its_bar() {
    const BOLT: u32 = 900_078;
    const BESIDE: u32 = 900_079;
    let mut bolt = nuke(BOLT);
    bolt.mana_cost = 0;
    let mut timed = self_aura(BESIDE, 0);
    timed.casting_time_index = CAST_3S;
    let mut fixture = friendly_players(TestMap::new().with_spells([bolt, timed]));
    let caster = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = FOE_TEMPLATE;
    });
    let victim = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 10.0;
    });
    let now = Instant::now();
    fixture
        .map()
        .start_creature_cast(caster, BOLT, victim, now, false, false)
        .expect("the bolt starts");

    assert!(
        fixture
            .map()
            .cast_ignore_current_casted_spell_untargeted(caster, BESIDE),
        "a timed cast that takes no slot starts beside it"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell),
        Some(BOLT),
        "and the bar stands"
    );

    complete(&mut fixture, now + Duration::from_secs(4));

    assert!(has_aura(&mut fixture, caster, BESIDE), "both land");
    assert!(!fixture.map().sim.cast.pending.contains_key(&caster));
}

/// A timed channel flagged to run while casting holds the channel slot, not the bar: it starts
/// beside a running cast and breaks nothing, a plain cast leaves it be, and a new channel breaks
/// it, with no `SMSG_CAST_RESULT`, as any channel's cancel. A running cast flagged the same way
/// holds no generic slot, so a new channel breaks that cast neither.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4233-4239,
/// :4250-4261), classic/src/game/Spells/Spell.cpp `Spell::Spell` (:469), `Spell::cancel` (:3105)
#[tokio::test]
async fn casts_allowed_while_casting_keep_clear_of_the_bar() {
    const BOLT: u32 = 900_080;
    const LONG_BOLT: u32 = 900_081;
    const VIGIL: u32 = 900_082;
    const RITE: u32 = 900_083;
    const WARD: u32 = 900_084;
    const ALLOW_CAST_WHILE_CASTING: u32 = 0x80;
    let beside = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .beside_casts
            .iter()
            .map(|(_, cast)| cast.spell)
            .collect::<Vec<u32>>()
    };
    let mut vigil = self_aura(VIGIL, 0);
    vigil.casting_time_index = CAST_3S;
    vigil.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    vigil.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    let mut rite = self_aura(RITE, 0);
    rite.casting_time_index = CAST_3S;
    rite.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    let mut ward = self_aura(WARD, 0);
    ward.casting_time_index = CAST_3S;
    ward.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    let mut fixture =
        dbc_rows(TestMap::new().with_spells([nuke(BOLT), nuke(LONG_BOLT), vigil, rite, ward]));
    let caster = mage(&mut fixture, &[BOLT, LONG_BOLT, VIGIL, RITE, WARD]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    let on_bar = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell)
    };
    let free_gcd = |fixture: &mut TestMap| {
        fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    };
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    free_gcd(&mut fixture);
    assert!(cast(&mut fixture, caster, VIGIL, Some(caster)));
    assert_eq!(on_bar(&mut fixture), Some(BOLT), "the channel broke no bar");
    assert_eq!(beside(&mut fixture), vec![VIGIL]);

    // A generic cast takes the bar and leaves the channel be.
    free_gcd(&mut fixture);
    assert!(cast(&mut fixture, caster, LONG_BOLT, Some(foe)));
    assert_eq!(on_bar(&mut fixture), Some(LONG_BOLT));
    assert_eq!(beside(&mut fixture), vec![VIGIL], "it may run beside one");

    // A new channel breaks the channel and the generic cast alike.
    free_gcd(&mut fixture);
    let _ = fixture.drain_packets(caster);
    assert!(cast(&mut fixture, caster, RITE, Some(caster)));
    assert_eq!(on_bar(&mut fixture), Some(RITE));
    assert!(beside(&mut fixture).is_empty(), "the old channel is gone");
    fixture.map().sim.cast.pending.clear();

    // The running cast's own flag: it holds no generic slot, and a new channel leaves it be.
    free_gcd(&mut fixture);
    assert!(cast(&mut fixture, caster, WARD, Some(caster)));
    assert_eq!(on_bar(&mut fixture), None, "it took no slot");
    free_gcd(&mut fixture);
    assert!(cast(&mut fixture, caster, RITE, Some(caster)));
    assert_eq!(beside(&mut fixture), vec![WARD], "the channel left it be");
    assert_eq!(on_bar(&mut fixture), Some(RITE));
}

/// An on-next-swing spell takes the melee slot and a plain Auto Shot the auto-repeat one, so
/// neither breaks a running channel; a generic cast does.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4229-4239,
/// :4270-4282)
#[tokio::test]
async fn only_a_generic_cast_breaks_the_channel_it_finds() {
    const STRIKE: u32 = 900_085;
    const QUICK: u32 = 900_086;
    const FLAY: u32 = 900_087;
    let mut strike = self_aura(STRIKE, 0);
    strike.attributes = 0x400;
    let mut flay = self_aura(FLAY, 0);
    flay.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    flay.duration_index = 6;
    let mut fixture = TestMap::new()
        .with_spells([strike, self_aura(QUICK, 0), flay])
        .with_dbc(|dbc| {
            dbc.push_spell_range(RANGE_30, 0.0, 30.0);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(6),
                    duration: 600_000,
                    duration_per_level: 0,
                    max_duration: 600_000,
                },
            );
        });
    let caster = mage(&mut fixture, &[STRIKE, QUICK, FLAY]);
    assert!(cast(&mut fixture, caster, FLAY, Some(caster)));
    let channeling = |fixture: &mut TestMap| fixture.map().sim.cast.channels.contains_key(&caster);
    assert!(channeling(&mut fixture));

    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, STRIKE, Some(caster)));
    assert!(channeling(&mut fixture), "the melee slot is another slot");

    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, QUICK, Some(caster)));
    assert!(!channeling(&mut fixture), "a generic cast breaks it");
}

/// `CasterAuraState` is held to what a client or a bot's brain asks for, and not to a server cast
/// of Revenge, which goes through with no defense window open. Upstream tests the column at no
/// cast: `UPSTREAM_BUGS.md` (`CasterAuraState` is never checked at a cast).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::IsNeedCastPassiveLikeSpellAtLearn`
/// (:3447-3448, the only read of the column), classic/src/game/Spells/Spell.cpp `Spell::CheckCast`
#[tokio::test]
async fn a_server_cast_is_not_held_to_the_casters_aura_state() {
    const REVENGE: u32 = 900_065;
    /// `AURA_STATE_DEFENSE`.
    const DEFENSE: u8 = 1;
    let mut revenge = self_aura(REVENGE, 0);
    revenge.caster_aura_state = DEFENSE;
    let mut fixture = dbc_rows(TestMap::new().with_spells([revenge]));
    let caster = mage(&mut fixture, &[REVENGE]);

    assert!(!cast(&mut fixture, caster, REVENGE, Some(caster)));
    assert_eq!(
        last_failure(&mut fixture, caster),
        Some(Reason::CASTER_AURASTATE.get()),
        "the client's cast keeps the port's gate"
    );

    fixture.map().cast_untriggered(caster, REVENGE, caster);

    assert!(
        has_aura(&mut fixture, caster, REVENGE),
        "the server's own cast goes through"
    );
}

/// A do-nothing `AuraScript`: what binding a script to a spell does to its amount, and nothing else.
struct BoundAura;

impl crate::scripts::AuraScript for BoundAura {}

/// A scripted aura's negative amount stays negative: the Goblin Woodcarver's Unarmed Woodcutter
/// (6467, -7 damage done, bound to `UnarmedWoodcutter`) read `i32::MAX` through the value script,
/// and the Axe Toss (6466) in the air landed for 2^31 on whoever it hit, the tank at full health
/// included (live R13). The toss lands in its own band: 62..=78 on the effect, the ranged roll,
/// the -7, then the 2 armor of a test player's 1 agility, whose 0.1% truncates a point off every
/// hit: 84..=115 lands as 83..=114.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (`OnAuraValueCalculate`, `int32`)
#[tokio::test]
async fn a_scripted_auras_negative_amount_stays_negative_and_axe_toss_lands_in_its_band() {
    const AXE_TOSS: u32 = 6466;
    const WOODCUTTER: u32 = 6467;
    const MOD_DAMAGE_DONE: u32 = 13;
    let mut toss = spell(AXE_TOSS);
    toss.effect = [EFFECT_WEAPON_DAMAGE, 0, 0];
    toss.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    toss.base_points = [61, 0, 0];
    toss.base_dice = [1, 0, 0];
    toss.die_sides = [17, 0, 0];
    toss.dmg_class = DAMAGE_CLASS_RANGED;
    toss.dmg_multiplier = [1.0; 3];
    toss.equipped_item_class = -1;
    let mut cutter = spell(WOODCUTTER);
    cutter.effect = [EFFECT_APPLY_AURA, 0, 0];
    cutter.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    cutter.apply_aura = [MOD_DAMAGE_DONE, 0, 0];
    cutter.base_points = [-8, 0, 0];
    cutter.base_dice = [1, 0, 0];
    cutter.die_sides = [1, 0, 0];
    cutter.misc_value = [1, 0, 0];
    cutter.dmg_multiplier = [1.0; 3];
    cutter.equipped_item_class = -1;
    let mut fixture = friendly_players(
        TestMap::new()
            .with_spells([toss.clone(), cutter.clone()])
            .with_aura_scripts([(
                WOODCUTTER,
                Box::new(BoundAura) as Box<dyn crate::scripts::AuraScript>,
            )]),
    );
    let woodcarver = fixture.spawn_creature(|creature| {
        creature.level = 19;
        creature.faction = FOE_TEMPLATE;
        creature.min_ranged_damage = 29.0;
        creature.max_ranged_damage = 44.0;
    });
    let tank = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 10.0;
        player.max_health = 100_000;
        player.health = 100_000;
    });
    let now = Instant::now();
    fixture.map().sim.cast.ignore_hit_calculation = true;
    fixture.map().land_spell(
        woodcarver,
        &cutter,
        woodcarver,
        0,
        None,
        now,
        spells::ALL_EFFECTS,
        0,
    );
    let amounts: Vec<i32> = fixture
        .map()
        .sim
        .aura
        .book
        .of(woodcarver)
        .iter()
        .flat_map(|aura| aura.modifiers.iter().map(|&(_, _, amount)| amount))
        .collect();
    assert_eq!(amounts, [-7], "the aura holds its own -7");
    for _ in 0..20 {
        if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(tank) {
            player.health = 100_000;
        }
        fixture.map().sim.cast.ignore_hit_calculation = true;
        fixture.map().land_spell(
            woodcarver,
            &toss,
            tank,
            0,
            None,
            now,
            spells::ALL_EFFECTS,
            0,
        );
        let health = fixture.map().sim.map.get(tank).map_or(0, Entity::health);
        let hit = 100_000 - health;
        assert!(
            (83..=114).contains(&hit),
            "an Axe Toss hits for 62..=78 + 29..=44 - 7 less armor, not {hit}"
        );
    }
}

/// `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING`.
const ALLOW_CAST_WHILE_CASTING: u32 = 0x80;

/// A 3-second self channel flagged to run beside a generic cast: it waits out its cast time in
/// [`CastState::beside_casts`](super::cast_state::CastState::beside_casts), holding the channel slot.
fn vigil(id: u32) -> SpellTemplate {
    let mut vigil = self_aura(id, 0);
    vigil.casting_time_index = CAST_3S;
    vigil.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    vigil.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    vigil
}

/// The spells running beside `caster`'s bar.
fn beside_bar(fixture: &mut TestMap, caster: ObjectGuid) -> Vec<u32> {
    fixture
        .map()
        .sim
        .cast
        .beside_casts
        .iter()
        .filter(|(unit, _)| *unit == caster)
        .map(|(_, cast)| cast.spell)
        .collect()
}

/// A mage who started `spell`, a timed channel, beside an empty bar.
fn mage_in_a_timed_channel(fixture: &mut TestMap, spell: u32) -> ObjectGuid {
    let caster = mage(fixture, &[spell]);
    assert!(cast(fixture, caster, spell, Some(caster)));
    assert_eq!(beside_bar(fixture, caster), vec![spell]);
    caster
}

/// `Spell::EffectInterruptCast` walks the slots, and a channel waiting out its cast time holds one:
/// it is cancelled and its school locked out, unless the channel is not interruptible.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectInterruptCast` (:3588-3615)
#[tokio::test]
async fn a_school_lockout_reaches_a_timed_channel() {
    const VIGIL: u32 = 900_090;
    const STUBBORN: u32 = 900_091;
    const KICK: u32 = 900_092;
    /// A `SpellDuration.dbc` row of ten seconds.
    const TEN_SECONDS: u32 = 9;
    const ARCANE: u8 = 6;
    let mut breakable = vigil(VIGIL);
    breakable.interrupt_flags = 0x08;
    breakable.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    breakable.school = ARCANE;
    let mut kick = spell(KICK);
    kick.duration_index = TEN_SECONDS;
    let mut fixture = TestMap::new()
        .with_spells([breakable, vigil(STUBBORN), kick.clone()])
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_3S, 3000);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(9),
                    duration: 10_000,
                    duration_per_level: 0,
                    max_duration: 10_000,
                },
            );
        });

    let caster = mage_in_a_timed_channel(&mut fixture, STUBBORN);
    fixture.map().effect_interrupt_cast(caster, &kick);
    assert_eq!(
        beside_bar(&mut fixture, caster),
        vec![STUBBORN],
        "a channel `IsInterruptible` refuses stays"
    );
    fixture.map().sim.cast.beside_casts.clear();
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);

    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);
    fixture.map().effect_interrupt_cast(caster, &kick);
    assert!(beside_bar(&mut fixture, caster).is_empty(), "it is broken");
    assert!(
        fixture
            .map()
            .sim
            .school_lockout
            .contains_key(&(caster, ARCANE)),
        "and its school locked out"
    );
}

/// Entering combat breaks a non-combat spell in the channel slot, waiting out its cast time or not.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7955-7959)
#[tokio::test]
async fn combat_breaks_a_timed_non_combat_channel() {
    const VIGIL: u32 = 900_093;
    let mut peaceful = vigil(VIGIL);
    peaceful.attributes = 0x1000_0000;
    let mut fixture = dbc_rows(TestMap::new().with_spells([peaceful]));
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);

    fixture.map().interrupt_non_combat_casts(caster);

    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// Taking off what a timed channel needs interrupts it, as it does a running one.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RemoveItemDependentAurasAndCasts`
/// (:18731-18734)
#[tokio::test]
async fn losing_the_item_breaks_a_timed_channel_that_needs_it() {
    const VIGIL: u32 = 900_094;
    let mut armed = vigil(VIGIL);
    armed.equipped_item_class = 4;
    armed.equipped_item_subclass_mask = 1 << 6;
    let mut fixture = dbc_rows(TestMap::new().with_spells([armed]));
    let caster = fixture.spawn_player(|player| {
        player.class = CLASS_MAGE;
        player.level = 60;
        player.spells.push(VIGIL);
        let mut shield = OwnedItem::test_dummy(903);
        shield.slot = crate::inventory::SLOT_OFF_HAND;
        shield.item_class = 4;
        shield.item_subclass = 6;
        shield.inventory_type = 14;
        player.items = vec![shield];
    });
    assert!(cast(&mut fixture, caster, VIGIL, Some(caster)));
    assert_eq!(beside_bar(&mut fixture, caster), vec![VIGIL]);

    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        for item in &mut player.items {
            item.slot = 23;
        }
    }
    fixture
        .map()
        .refresh_gear(caster, &[crate::inventory::SLOT_OFF_HAND]);

    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// A cast flight interrupts every spell in hand but the one flying the rider, the channel slot's
/// included.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17142-17144)
#[tokio::test]
async fn a_cast_flight_breaks_a_timed_channel_unless_it_flies_the_rider() {
    const VIGIL: u32 = 900_095;
    const FLIGHT: u32 = 900_096;
    let mut fixture = dbc_rows(TestMap::new().with_spells([vigil(VIGIL)]));
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);

    super::taxi_state::prepare_cast_rider(fixture.map(), caster, VIGIL);
    assert_eq!(
        beside_bar(&mut fixture, caster),
        vec![VIGIL],
        "the spell flying the rider stays"
    );

    super::taxi_state::prepare_cast_rider(fixture.map(), caster, FLIGHT);
    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// A silence stops the spells a silence prevents, slot by slot: a timed channel of that kind goes,
/// and one that is not stays, whatever the bar held.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModSilence` (:2794-2799)
#[tokio::test]
async fn a_silence_reaches_the_channel_slot_on_its_own_merits() {
    const VIGIL: u32 = 900_097;
    const STUBBORN: u32 = 900_098;
    const BOLT: u32 = 900_099;
    const HUSH: u32 = 900_100;
    let mut magic = vigil(VIGIL);
    magic.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut bolt = nuke(BOLT);
    bolt.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut hush = self_aura(HUSH, 0);
    hush.apply_aura = [auras::AURA_MOD_SILENCE, 0, 0];
    let mut fixture =
        dbc_rows(TestMap::new().with_spells([magic, vigil(STUBBORN), bolt, hush.clone()]));

    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);
    aura_state::apply_spell_auras(fixture.map(), caster, caster, &hush, 0, spells::ALL_EFFECTS);
    assert!(
        beside_bar(&mut fixture, caster).is_empty(),
        "the magic channel is stopped"
    );

    let caster = mage(&mut fixture, &[STUBBORN, BOLT]);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.position.x = 5.0;
    });
    assert!(cast(&mut fixture, caster, STUBBORN, Some(caster)));
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    aura_state::apply_spell_auras(fixture.map(), caster, caster, &hush, 0, spells::ALL_EFFECTS);
    assert!(
        !fixture.map().sim.cast.pending.contains_key(&caster),
        "the bolt is silenced"
    );
    assert_eq!(
        beside_bar(&mut fixture, caster),
        vec![STUBBORN],
        "a channel the silence does not prevent stays"
    );
}

/// `InterruptSpellsWithChannelFlags` reads the channel slot's spell whatever its state, and so does
/// the damage sweep, which breaks a timed channel flagged to break on damage.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::InterruptSpellsWithChannelFlags`
/// (:4399-4403), `Unit::InterruptOrDelaySpell` (:1291-1316)
#[tokio::test]
async fn the_channel_flags_reach_a_timed_channel() {
    const EMOTED: u32 = 900_101;
    const STRUCK: u32 = 900_102;
    /// `AURA_INTERRUPT_FLAG_ANIM_CANCELS`.
    const ANIM_CANCELS: u32 = 0x20;
    /// `AURA_INTERRUPT_FLAG_DAMAGE`.
    const DAMAGE: u32 = 0x2;
    let mut emoted = vigil(EMOTED);
    emoted.channel_interrupt_flags = ANIM_CANCELS;
    let mut struck = vigil(STRUCK);
    struck.channel_interrupt_flags = DAMAGE;
    let mut fixture = dbc_rows(TestMap::new().with_spells([emoted, struck]));
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
    });

    let caster = mage_in_a_timed_channel(&mut fixture, EMOTED);
    fixture.map().break_spell_channel(caster, DAMAGE);
    assert_eq!(
        beside_bar(&mut fixture, caster),
        vec![EMOTED],
        "another flag"
    );
    fixture.map().break_spell_channel(caster, ANIM_CANCELS);
    assert!(beside_bar(&mut fixture, caster).is_empty(), "its flag");

    let caster = mage_in_a_timed_channel(&mut fixture, STRUCK);
    fixture
        .map()
        .spell_pushback(caster, foe, super::DamageKind::Direct, Instant::now());
    assert!(
        beside_bar(&mut fixture, caster).is_empty(),
        "the hit breaks it"
    );
}

/// The damage sweep's first arm runs on any spell in a slot while it waits out its cast time: a hit
/// pushes a player's timed channel back as it does his cast bar, or cancels it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::InterruptOrDelaySpell` (:1279-1287),
/// classic/src/game/Spells/Spell.cpp `Spell::Delayed` (:6803-6840)
#[tokio::test]
async fn a_hit_pushes_a_timed_channel_back_or_cancels_it() {
    const PUSHED: u32 = 900_104;
    const CANCELLED: u32 = 900_105;
    let mut pushed = vigil(PUSHED);
    pushed.interrupt_flags = spells::SPELL_INTERRUPT_FLAG_DAMAGE_PUSHBACK;
    let mut cancelled = vigil(CANCELLED);
    cancelled.interrupt_flags = spells::SPELL_INTERRUPT_FLAG_DAMAGE_CANCELS;
    let mut fixture = dbc_rows(TestMap::new().with_spells([pushed, cancelled]));
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
    });

    let caster = mage_in_a_timed_channel(&mut fixture, PUSHED);
    let running = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .beside_casts
            .first()
            .map(|(_, cast)| (cast.complete_at, cast.pushbacks))
            .expect("the channel is running")
    };
    let (before, _) = running(&mut fixture);
    let now = before - Duration::from_millis(1500);
    fixture
        .map()
        .spell_pushback(caster, foe, super::DamageKind::Direct, now);
    assert_eq!(
        running(&mut fixture),
        (before + Duration::from_millis(1000), 1)
    );
    fixture.map().sim.cast.beside_casts.clear();

    let caster = mage_in_a_timed_channel(&mut fixture, CANCELLED);
    fixture
        .map()
        .spell_pushback(caster, foe, super::DamageKind::Direct, Instant::now());
    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// A unit going out of reach takes the spells aimed at it with it, a channel in the slot among them.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::InterruptSpellsCastedOnMe` (:11818-11823)
#[tokio::test]
async fn a_timed_channel_at_a_unit_is_interrupted_with_the_rest() {
    const VIGIL: u32 = 900_106;
    let mut fixture = friendly_players(TestMap::new().with_spells([vigil(VIGIL)]));
    let caster = fixture.spawn_player(|player| {
        player.race = 1;
        player.class = CLASS_MAGE;
        player.level = 60;
        player.spells.push(VIGIL);
    });
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });
    assert!(cast(&mut fixture, caster, VIGIL, Some(caster)));
    if let Some((_, cast)) = fixture.map().sim.cast.beside_casts.first_mut() {
        cast.target = foe;
    }

    fixture.map().interrupt_spells_casted_on_me(foe, false);

    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// A unit holds still for a channel, waiting out its cast time or not: the movement read of
/// `IsNonMeleeSpellCasted` leaves the channel's attribute out, where the plain read does not count
/// it at all.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsNonMeleeSpellCasted` (:4363-4373)
#[tokio::test]
async fn a_timed_channel_holds_movement_but_is_no_cast_to_the_ai() {
    const VIGIL: u32 = 900_107;
    let mut fixture = dbc_rows(TestMap::new().with_spells([vigil(VIGIL)]));
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);

    assert!(fixture.map().casting_holds_movement(caster));
    assert!(!fixture.map().is_non_melee_spell_casted(caster));
}

/// What reads the channel slot itself sees a channel waiting out its cast time.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::GetCurrentSpell`
#[tokio::test]
async fn a_scripts_channel_test_sees_a_timed_channel() {
    const VIGIL: u32 = 900_108;
    let mut fixture = dbc_rows(TestMap::new().with_spells([vigil(VIGIL)]));
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);

    let ctx = super::ScriptCtx {
        task: fixture.map(),
        me: caster,
    };

    assert!(ctx.is_channeling());
}

/// The channel slot takes one spell: a triggered channel breaks the one waiting out its cast time.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3090-3092),
/// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4226)
#[tokio::test]
async fn a_triggered_channel_takes_the_slot_from_a_timed_one() {
    const VIGIL: u32 = 900_109;
    const FLAY: u32 = 900_110;
    let mut flay = self_aura(FLAY, 0);
    flay.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    flay.duration_index = 6;
    let mut fixture = TestMap::new()
        .with_spells([vigil(VIGIL), flay])
        .with_dbc(|dbc| {
            dbc.push_spell_cast_time(CAST_3S, 3000);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(6),
                    duration: 600_000,
                    duration_per_level: 0,
                    max_duration: 600_000,
                },
            );
        });
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);

    cast_state::execute_cast(fixture.map(), caster, FLAY, caster, 0, None, None, true);

    assert_eq!(fixture.map().channel_slot_spell(caster), Some(FLAY));
    assert!(beside_bar(&mut fixture, caster).is_empty());
}

/// A health cost the caster cannot pay finishes what stands in the channel slot, waiting out its
/// cast time or not: it never lands.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicDummyTick` (:5705-5706),
/// classic/src/game/Entities/Unit.cpp `Unit::FinishSpell` (:4331-4341)
#[tokio::test]
async fn finishing_the_channel_slot_ends_a_timed_channel_unlanded() {
    const VIGIL: u32 = 900_111;
    let mut fixture = dbc_rows(TestMap::new().with_spells([vigil(VIGIL)]));
    let caster = mage_in_a_timed_channel(&mut fixture, VIGIL);
    let start = Instant::now();

    fixture.map().finish_timed_channel_beside(caster);

    assert!(beside_bar(&mut fixture, caster).is_empty());
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(!has_aura(&mut fixture, caster, VIGIL));
}

/// A self channel of ten minutes that opens at once.
fn flay(id: u32) -> SpellTemplate {
    let mut flay = self_aura(id, 0);
    flay.attributes_ex = spells::SPELL_ATTR_EX_IS_CHANNELED;
    flay.duration_index = 6;
    flay
}

/// [`friendly_players`]' rows plus the ten-minute duration [`flay`] names.
fn channel_rows(fixture: TestMap) -> TestMap {
    fixture.with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_spell_cast_time(CAST_INSTANT, 0);
        dbc.push_spell_range(RANGE_30, 0.0, 30.0);
        dbc.push_race(1, 49, 50, 1);
        dbc.push_faction_template(1, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(FOE_TEMPLATE, 20, 0b10, 0b10, 0b01);
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(6),
                duration: 600_000,
                duration_per_level: 0,
                max_duration: 600_000,
            });
    })
}

/// An AI cast is refused by a plain channel and no other: a triggered channel or one flagged to
/// run while casting is no cast to `IsNonMeleeSpellCasted(false)`. The cast then takes its slot as
/// any other does: it breaks the triggered channel and leaves the flagged one be, and a new channel
/// breaks both.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan` (:178-179),
/// classic/src/game/Entities/Unit.cpp `Unit::IsNonMeleeSpellCasted` (:4363-4373),
/// `Unit::SetCurrentCastedSpell` (:4233-4239, :4250-4253), classic/src/game/Spells/Spell.cpp
/// `Spell::Prepare` (:3071-3072)
#[tokio::test]
async fn an_ai_cast_takes_its_slot_from_a_channel_it_is_not_held_by() {
    const FLAY: u32 = 900_112;
    const FLAGGED: u32 = 900_113;
    const SPARK: u32 = 900_114;
    const RITE: u32 = 900_115;
    const TIMED: u32 = 900_116;
    let mut flagged = flay(FLAGGED);
    flagged.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    let mut spark = self_aura(SPARK, 0);
    spark.casting_time_index = CAST_INSTANT;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        flay(FLAY),
        flagged,
        spark,
        flay(RITE),
        vigil(TIMED),
    ]));
    let (caster, _) = creature_and_victim(&mut fixture, 10.0);
    let channel = |fixture: &mut TestMap| fixture.map().channel_slot_spell(caster);
    let free_gcd = |fixture: &mut TestMap| {
        fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
        fixture.map().sim.cooldown_state.gcd_categories.clear();
    };
    let now = Instant::now();

    // A plain channel holds the AI.
    cast_state::execute_cast(fixture.map(), caster, FLAY, caster, 0, None, None, false);
    assert_eq!(channel(&mut fixture), Some(FLAY));
    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: caster,
    };
    assert!(!ctx.cast(caster, SPARK), "the script cast waits");
    assert!(
        !fixture
            .map()
            .do_cast_spell_if_can(caster, None, SPARK, 0, now),
        "the EventAI's too"
    );
    assert_eq!(channel(&mut fixture), Some(FLAY));
    fixture.map().cancel_spell_channel(caster);

    // A triggered one does not, and the cast breaks it.
    cast_state::execute_cast(fixture.map(), caster, FLAY, caster, 0, None, None, true);
    assert!(fixture.map().can_execute_combat_action(caster));
    assert!(
        fixture
            .map()
            .do_cast_spell_if_can(caster, None, SPARK, 0, now)
    );
    assert_eq!(channel(&mut fixture), None, "the generic cast broke it");
    free_gcd(&mut fixture);

    // A flagged one neither, and the cast leaves it be.
    cast_state::execute_cast(fixture.map(), caster, FLAGGED, caster, 0, None, None, false);
    assert!(
        fixture
            .map()
            .do_cast_spell_if_can(caster, None, SPARK, 0, now)
    );
    assert_eq!(channel(&mut fixture), Some(FLAGGED), "it runs beside it");
    free_gcd(&mut fixture);

    // A new channel takes the slot from it.
    fixture
        .map()
        .start_creature_cast(caster, RITE, caster, now, false, false)
        .expect("the channel starts");
    assert_eq!(channel(&mut fixture), Some(RITE));
    fixture.map().cancel_spell_channel(caster);
    free_gcd(&mut fixture);

    // And from a timed one.
    fixture
        .map()
        .start_creature_cast(caster, TIMED, caster, now, false, false)
        .expect("the timed channel starts");
    assert_eq!(beside_bar(&mut fixture, caster), vec![TIMED]);
    free_gcd(&mut fixture);
    fixture
        .map()
        .start_creature_cast(caster, RITE, caster, now, false, false)
        .expect("the channel starts");
    assert!(beside_bar(&mut fixture, caster).is_empty());
    assert_eq!(channel(&mut fixture), Some(RITE));
}

/// A plain channel holds a creature from its combat actions.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CanExecuteCombatAction` (:778-781)
#[tokio::test]
async fn a_channelling_creature_is_held_from_combat_actions() {
    const FLAY: u32 = 900_117;
    let mut fixture = channel_rows(TestMap::new().with_spells([flay(FLAY)]));
    let (caster, _) = creature_and_victim(&mut fixture, 10.0);
    cast_state::execute_cast(fixture.map(), caster, FLAY, caster, 0, None, None, false);

    assert!(!fixture.map().can_execute_combat_action(caster));
}

/// An on-next-swing spell for a creature, its aura landing on the creature itself.
fn creature_strike(id: u32, cast_time: u32) -> SpellTemplate {
    let mut strike = self_aura(id, 0);
    strike.attributes = 0x400;
    strike.casting_time_index = cast_time;
    strike
}

/// Runs `caster`'s next main-hand swing at `victim`.
fn swing_at(fixture: &mut TestMap, caster: ObjectGuid, victim: ObjectGuid, now: Instant) {
    let at = fixture
        .map()
        .sim
        .map
        .get(caster)
        .map(Entity::position)
        .expect("the attacker stands in the world");
    fixture.map().swing(caster, victim, &at, now, false);
}

/// `Spell::Prepare` runs no on-next-swing spell, instant or timed: it stands in the melee slot, on no
/// bar, and the next main-hand swing runs it in the swing's place. The swing's timer runs on as for
/// any swing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3083), `Spell::update` (:3568),
/// classic/src/game/Entities/Unit.cpp `Unit::AttackerStateUpdate` (:2632-2642)
#[tokio::test]
async fn a_creatures_on_next_swing_spell_waits_for_the_swing_and_takes_its_place() {
    const STRIKE: u32 = 900_118;
    const TIMED: u32 = 900_119;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        creature_strike(STRIKE, CAST_INSTANT),
        creature_strike(TIMED, CAST_3S),
    ]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    fixture.map().begin_attack(caster, victim, now);
    let health = |fixture: &mut TestMap| fixture.map().sim.map.get(victim).map(Entity::health);
    let before = health(&mut fixture);
    for spell in [STRIKE, TIMED] {
        fixture
            .map()
            .start_creature_cast(caster, spell, caster, now, false, false)
            .expect("the swing spell starts");
        assert!(
            !fixture.map().sim.cast.pending.contains_key(&caster),
            "it holds no bar"
        );
        complete(&mut fixture, now + Duration::from_secs(4));
        assert!(!has_aura(&mut fixture, caster, spell), "it waits the swing");

        let swung_at = now + Duration::from_secs(5);
        swing_at(&mut fixture, caster, victim, swung_at);

        assert!(has_aura(&mut fixture, caster, spell), "the swing runs it");
        assert_eq!(health(&mut fixture), before, "no white swing with it");
        let next = fixture
            .map()
            .sim
            .melee
            .state
            .get(&caster)
            .map(|state| state.next_swing_at);
        assert!(next.is_some_and(|next| next > swung_at), "the timer rearms");
        fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
        fixture.map().sim.cooldown_state.gcd_categories.clear();
    }
}

/// The melee slot takes one spell, and stopping the attack or an AI's next cast empties it. A silence
/// stops a spell it prevents there too. Its target leaving the map cancels it, whatever its timer;
/// its target dying does while the timer runs.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4226),
/// `Unit::MeleeAttackStop` (:6398-6406), classic/src/game/AI/BaseAI/UnitAI.cpp
/// `UnitAI::DoCastSpellIfCan` (:208-209), classic/src/game/Spells/SpellAuras.cpp
/// `Aura::HandleAuraModSilence` (:2795-2799), classic/src/game/Spells/Spell.cpp `Spell::update`
/// (:3527-3531, :3555-3559)
#[tokio::test]
async fn the_melee_slot_empties_as_a_cast_slot_does() {
    const STRIKE: u32 = 900_120;
    const CLEAVE: u32 = 900_121;
    const HUSHED: u32 = 900_122;
    const AIMED: u32 = 900_123;
    const SPARK: u32 = 900_124;
    const HUSH: u32 = 900_125;
    let mut hushed = creature_strike(HUSHED, CAST_INSTANT);
    hushed.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut aimed = creature_strike(AIMED, CAST_3S);
    aimed.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    aimed.range_index = RANGE_30;
    let mut hush = self_aura(HUSH, 0);
    hush.apply_aura = [auras::AURA_MOD_SILENCE, 0, 0];
    let mut spark = self_aura(SPARK, 0);
    spark.casting_time_index = CAST_INSTANT;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        creature_strike(STRIKE, CAST_INSTANT),
        creature_strike(CLEAVE, CAST_INSTANT),
        hushed,
        aimed,
        spark,
        hush.clone(),
    ]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    fixture.map().begin_attack(caster, victim, now);
    let queued = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .melee_slot
            .get(&caster)
            .map(|cast| cast.spell)
    };
    let queue = |fixture: &mut TestMap, spell: u32, target: ObjectGuid| {
        fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
        fixture.map().sim.cooldown_state.gcd_categories.clear();
        fixture
            .map()
            .start_creature_cast(caster, spell, target, now, false, false)
            .expect("the swing spell starts");
    };

    queue(&mut fixture, STRIKE, caster);
    assert_eq!(queued(&mut fixture), Some(STRIKE));
    queue(&mut fixture, CLEAVE, caster);
    assert_eq!(queued(&mut fixture), Some(CLEAVE), "one spell to the slot");

    assert!(
        fixture
            .map()
            .do_cast_spell_if_can(caster, None, SPARK, 0, now),
        "a melee spell is no cast to the AI"
    );
    assert_eq!(queued(&mut fixture), None, "and its next cast drops it");

    queue(&mut fixture, HUSHED, caster);
    aura_state::apply_spell_auras(fixture.map(), caster, caster, &hush, 0, spells::ALL_EFFECTS);
    assert_eq!(queued(&mut fixture), None, "the silence stops it");
    aura_state::remove_aura(fixture.map(), caster, HUSH);

    queue(&mut fixture, STRIKE, caster);
    fixture.map().end_attack(caster);
    assert_eq!(queued(&mut fixture), None, "no attack, no melee spell");
    fixture.map().begin_attack(caster, victim, now);

    // A dead target cancels it while its timer runs, and not after.
    queue(&mut fixture, AIMED, victim);
    complete(&mut fixture, now + Duration::from_secs(4));
    assert_eq!(queued(&mut fixture), Some(AIMED), "its target lives");
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(victim) {
        player.health = 0;
    }
    complete(&mut fixture, now + Duration::from_secs(4));
    assert_eq!(queued(&mut fixture), Some(AIMED), "the timer has run out");
    if let Some(cast) = fixture.map().sim.cast.melee_slot.get_mut(&caster) {
        cast.complete_at = now + Duration::from_secs(9);
    }
    complete(&mut fixture, now + Duration::from_secs(4));
    assert_eq!(queued(&mut fixture), None, "a running timer cancels it");
}

/// A spell waiting on a swing strikes that swing's victim, whoever it was cast at: an AI's cast at
/// a unit it has turned from, a warrior's Heroic Strike after a change of target. Upstream's goes
/// to the unit it was queued at, or is lost out of that unit's reach: `UPSTREAM_BUGS.md` (A queued
/// melee spell strikes the unit it was queued at, not the swing's victim).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AttackerStateUpdate` (:2632-2642); vmangos:
/// Objects/Unit.cpp `Unit::AttackerStateUpdate` (:2177-2181)
#[tokio::test]
async fn a_swing_spell_strikes_the_swings_victim() {
    const STRIKE: u32 = 900_170;
    let mut aimed = nuke(STRIKE);
    aimed.attributes = 0x400;
    aimed.casting_time_index = CAST_INSTANT;
    aimed.mana_cost = 0;
    let mut fixture = channel_rows(TestMap::new().with_spells([aimed]));
    let (caster, first) = creature_and_victim(&mut fixture, 1.0);
    let second = fixture.spawn_player(|player| {
        player.race = 1;
        player.level = 60;
        player.health = 50_000;
        player.max_health = 50_000;
        player.position.x = 2.0;
    });
    let now = Instant::now();
    fixture.map().begin_attack(caster, first, now);
    fixture
        .map()
        .start_creature_cast(caster, STRIKE, first, now, false, false)
        .expect("the swing spell starts");
    let health = |fixture: &mut TestMap, who: ObjectGuid| {
        fixture.map().sim.map.get(who).map_or(0, Entity::health)
    };

    swing_at(&mut fixture, caster, second, now);

    assert_eq!(
        health(&mut fixture, first),
        50_000,
        "the old target is spared"
    );
    assert!(health(&mut fixture, second) < 50_000, "the victim takes it");
}

/// A player's queued spell keeps the unit it was cast at: that unit leaving the map cancels it, as
/// it cancels any `Spell` that names it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3527-3531)
#[tokio::test]
async fn a_players_queued_swing_spell_ends_when_its_target_leaves_the_map() {
    const STRIKE: u32 = 900_171;
    let mut aimed = nuke(STRIKE);
    aimed.attributes = 0x400;
    aimed.casting_time_index = CAST_INSTANT;
    aimed.mana_cost = 0;
    let mut fixture = channel_rows(TestMap::new().with_spells([aimed]));
    let warrior = mage(&mut fixture, &[STRIKE]);
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.position.x = 2.0;
    });
    let now = Instant::now();
    fixture.map().begin_attack(warrior, mob, now);
    assert!(cast(&mut fixture, warrior, STRIKE, Some(mob)));
    fixture.drain_packets(warrior);

    complete(&mut fixture, now + Duration::from_secs(1));
    assert!(
        fixture
            .map()
            .sim
            .melee
            .next_swing_spell
            .contains_key(&warrior),
        "it waits for the swing"
    );

    fixture.map().sim.map.remove(mob);
    complete(&mut fixture, now + Duration::from_secs(2));

    assert!(
        !fixture
            .map()
            .sim
            .melee
            .next_swing_spell
            .contains_key(&warrior),
        "the queue empties"
    );
    assert_eq!(
        last_failure(&mut fixture, warrior),
        Some(Reason::INTERRUPTED.get())
    );
}

/// An auto-repeat spell does not go off from `Spell::Prepare` either, timed or not: it takes the
/// auto-repeat slot, the shots come on the ranged timer, and a generic cast breaks it when the
/// running spell is flagged to be.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3083), `Spell::update` (:3568),
/// classic/src/game/Entities/Unit.cpp `Unit::_UpdateAutoRepeatSpell` (:4137-4214),
/// `Unit::SetCurrentCastedSpell` (:4241-4247)
#[tokio::test]
async fn a_creatures_auto_repeat_spell_takes_the_slot_and_fires_on_the_ranged_timer() {
    const SHOOT: u32 = 900_126;
    const WAND: u32 = 900_127;
    const SPARK: u32 = 900_128;
    /// `SPELL_ATTR_EX2_AUTO_REPEAT`.
    const AUTO_REPEAT: u32 = 0x20;
    let shot = |id: u32| {
        let mut shot = self_aura(id, 0);
        shot.attributes_ex2 = AUTO_REPEAT;
        shot.casting_time_index = CAST_INSTANT;
        shot.range_index = RANGE_30;
        shot
    };
    let mut wand = shot(WAND);
    wand.attributes_ex3 = spells::SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT;
    let mut spark = self_aura(SPARK, 0);
    spark.casting_time_index = CAST_INSTANT;
    let mut fixture = channel_rows(TestMap::new().with_spells([shot(SHOOT), wand, spark]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    fixture.map().begin_attack(caster, victim, now);
    let armed = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .melee
            .auto_repeat
            .get(&caster)
            .map(|state| state.spell)
    };

    fixture
        .map()
        .start_creature_cast(caster, SHOOT, victim, now, false, false)
        .expect("the shot starts");

    assert_eq!(armed(&mut fixture), Some(SHOOT));
    assert!(
        !fixture.map().sim.cast.pending.contains_key(&caster),
        "it holds no bar"
    );
    complete(&mut fixture, now + Duration::from_secs(4));
    assert!(
        !has_aura(&mut fixture, caster, SHOOT),
        "its bar does not end"
    );

    // The wind-up, then the shot.
    fixture.map().update_auto_repeat(now);
    fixture
        .map()
        .update_auto_repeat(now + Duration::from_secs(1));
    complete(&mut fixture, now + Duration::from_secs(8));
    assert!(has_aura(&mut fixture, caster, SHOOT), "the shot fired");
    aura_state::remove_aura(fixture.map(), caster, SHOOT);

    // A plain auto-repeat stands up to a generic cast; the AI is held by it.
    assert!(
        !fixture
            .map()
            .do_cast_spell_if_can(caster, None, SPARK, 0, now),
        "the slot holds the AI"
    );
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(fixture.map().cast_untriggered_at_self(caster, SPARK));
    assert_eq!(armed(&mut fixture), Some(SHOOT), "a plain one stands");

    // One flagged to be broken is broken, and the slot takes the newest.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    fixture.map().sim.cast.next_raw_cast = true;
    fixture
        .map()
        .start_creature_cast(caster, WAND, victim, now, false, false)
        .expect("the wand starts");
    assert_eq!(armed(&mut fixture), Some(WAND));
    fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(fixture.map().cast_untriggered_at_self(caster, SPARK));
    assert_eq!(armed(&mut fixture), None, "the wand is broken");
}

/// A moving creature holds its fire, and a spell moving interrupts ends.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::_UpdateAutoRepeatSpell` (:4140-4152)
#[tokio::test]
async fn a_moving_creature_holds_its_auto_repeat() {
    const SHOOT: u32 = 900_129;
    /// `SPELL_ATTR_EX2_AUTO_REPEAT`.
    const AUTO_REPEAT: u32 = 0x20;
    let mut shot = self_aura(SHOOT, 0);
    shot.attributes_ex2 = AUTO_REPEAT;
    shot.casting_time_index = CAST_INSTANT;
    shot.range_index = RANGE_30;
    let mut fixture = channel_rows(TestMap::new().with_spells([shot]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    fixture.map().begin_attack(caster, victim, now);
    fixture
        .map()
        .start_creature_cast(caster, SHOOT, victim, now, false, false)
        .expect("the shot starts");
    fixture.map().update_auto_repeat(now);

    fixture
        .map()
        .sim
        .movement_info
        .entry(caster)
        .or_default()
        .flags = wire::MOVEFLAG_MASK_IS_MOVING;
    fixture
        .map()
        .update_auto_repeat(now + Duration::from_secs(1));

    assert!(!has_aura(&mut fixture, caster, SHOOT), "it holds its fire");

    fixture.map().sim.movement_info.remove(&caster);
    fixture
        .map()
        .update_auto_repeat(now + Duration::from_secs(2));
    fixture
        .map()
        .update_auto_repeat(now + Duration::from_secs(3));
    assert!(
        has_aura(&mut fixture, caster, SHOOT),
        "and resumes standing"
    );
}

/// A player's queued on-next-swing spell stands in the melee slot as a creature's does: stopping
/// the attack interrupts it and tells him, a second one takes the slot from the first, and a
/// silence stops one it prevents. A spell that reserved no global cooldown frees nobody else's.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeAttackStop` (:6398-6406),
/// `Unit::SetCurrentCastedSpell` (:4226), classic/src/game/Spells/SpellAuras.cpp
/// `Aura::HandleAuraModSilence` (:2795-2799), classic/src/game/Spells/Spell.cpp `Spell::cancel`
/// (:3100-3125), classic/src/game/Entities/Object.cpp `WorldObject::ResetGCD` (:2800-2811)
#[tokio::test]
async fn a_players_queued_swing_spell_empties_as_a_melee_slot_does() {
    const STRIKE: u32 = 900_130;
    const CLEAVE: u32 = 900_131;
    const HUSHED: u32 = 900_132;
    const HUSH: u32 = 900_133;
    /// A global-cooldown category none of the swing spells is in.
    const OTHER_CATEGORY: u32 = 133;
    let mut hushed = creature_strike(HUSHED, CAST_INSTANT);
    hushed.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut hush = self_aura(HUSH, 0);
    hush.apply_aura = [auras::AURA_MOD_SILENCE, 0, 0];
    let mut fixture = channel_rows(TestMap::new().with_spells([
        creature_strike(STRIKE, CAST_INSTANT),
        creature_strike(CLEAVE, CAST_INSTANT),
        hushed,
        hush.clone(),
    ]));
    let warrior = mage(&mut fixture, &[STRIKE, CLEAVE, HUSHED]);
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });
    let now = Instant::now();
    fixture.map().begin_attack(warrior, mob, now);
    let queued = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .melee
            .next_swing_spell
            .get(&warrior)
            .map(|queued| queued.spell)
    };

    assert!(cast(&mut fixture, warrior, STRIKE, Some(warrior)));
    assert_eq!(queued(&mut fixture), Some(STRIKE));
    fixture.drain_packets(warrior);

    // A second swing spell takes the slot, and the first is interrupted.
    assert!(cast(&mut fixture, warrior, CLEAVE, Some(warrior)));
    assert_eq!(queued(&mut fixture), Some(CLEAVE), "one spell to the slot");
    assert_eq!(
        last_failure(&mut fixture, warrior),
        Some(Reason::INTERRUPTED.get()),
        "the displaced spell is interrupted"
    );

    // Stopping the attack interrupts what is queued, and leaves another category's GCD running.
    let ready = now + Duration::from_secs(60);
    fixture
        .map()
        .sim
        .cooldown_state
        .gcd_ready
        .insert(warrior, ready);
    fixture
        .map()
        .sim
        .cooldown_state
        .gcd_categories
        .insert((warrior, OTHER_CATEGORY), ready);
    fixture.map().end_attack(warrior);
    assert_eq!(queued(&mut fixture), None, "no attack, no melee spell");
    assert_eq!(
        last_failure(&mut fixture, warrior),
        Some(Reason::INTERRUPTED.get()),
        "the client drops the queued highlight"
    );
    assert_eq!(
        fixture.map().sim.cooldown_state.gcd_ready.get(&warrior),
        Some(&ready),
        "the swing spell reserved no global cooldown to free"
    );
    assert!(
        fixture
            .map()
            .sim
            .cooldown_state
            .gcd_categories
            .contains_key(&(warrior, OTHER_CATEGORY))
    );

    // A silence stops only what it prevents.
    fixture.map().begin_attack(warrior, mob, now);
    assert!(cast(&mut fixture, warrior, STRIKE, Some(warrior)));
    aura_state::apply_spell_auras(
        fixture.map(),
        warrior,
        warrior,
        &hush,
        0,
        spells::ALL_EFFECTS,
    );
    assert_eq!(
        queued(&mut fixture),
        Some(STRIKE),
        "it does not prevent this"
    );
    aura_state::remove_aura(fixture.map(), warrior, HUSH);
    assert!(cast(&mut fixture, warrior, HUSHED, Some(warrior)));
    aura_state::apply_spell_auras(
        fixture.map(),
        warrior,
        warrior,
        &hush,
        0,
        spells::ALL_EFFECTS,
    );
    assert_eq!(queued(&mut fixture), None, "the silence stops it");
}

/// Arms `shooter`'s auto-repeat slot with `spell`.
fn arm_auto_repeat(fixture: &mut TestMap, shooter: ObjectGuid, spell: u32, target: ObjectGuid) {
    fixture.map().sim.melee.auto_repeat.insert(
        shooter,
        super::melee_state::AutoRepeatState {
            spell,
            target,
            next_shot_at: Instant::now(),
            first_cast: false,
        },
    );
}

/// The auto-repeat spell `shooter` runs.
fn armed_auto_repeat(fixture: &mut TestMap, shooter: ObjectGuid) -> Option<u32> {
    fixture
        .map()
        .sim
        .melee
        .auto_repeat
        .get(&shooter)
        .map(|state| state.spell)
}

/// A player's cast breaks his auto-repeat by the flag of the spell RUNNING there, not its own:
/// wand Shoot carries it and goes at the first generic cast, Auto Shot does not and stays through
/// a spell that carries it. A melee spell breaks neither, and a second auto-repeat takes the slot.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4226, :4241-4247,
/// :4263-4266)
#[tokio::test]
async fn a_players_cast_breaks_his_auto_repeat_by_the_running_spells_flag() {
    const AUTO_SHOT: u32 = 900_134;
    const WAND: u32 = 900_135;
    const SPARK: u32 = 900_136;
    const FLAGGED_SPARK: u32 = 900_137;
    const STRIKE: u32 = 900_138;
    let mut wand = self_aura(WAND, 0);
    wand.attributes_ex3 = spells::SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT;
    let mut auto_shot = self_aura(AUTO_SHOT, 0);
    auto_shot.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    wand.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    let mut spark = self_aura(SPARK, 0);
    spark.casting_time_index = CAST_INSTANT;
    let mut flagged_spark = self_aura(FLAGGED_SPARK, 0);
    flagged_spark.casting_time_index = CAST_INSTANT;
    flagged_spark.attributes_ex3 = spells::SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        auto_shot,
        wand,
        spark,
        flagged_spark,
        creature_strike(STRIKE, CAST_INSTANT),
    ]));
    let hunter = mage(
        &mut fixture,
        &[AUTO_SHOT, WAND, SPARK, FLAGGED_SPARK, STRIKE],
    );
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
    });

    arm_auto_repeat(&mut fixture, hunter, AUTO_SHOT, mob);
    assert!(cast(&mut fixture, hunter, FLAGGED_SPARK, Some(hunter)));
    assert_eq!(
        armed_auto_repeat(&mut fixture, hunter),
        Some(AUTO_SHOT),
        "the new spell's flag is not what is read"
    );

    arm_auto_repeat(&mut fixture, hunter, WAND, mob);
    assert!(cast(&mut fixture, hunter, STRIKE, Some(hunter)));
    assert_eq!(
        armed_auto_repeat(&mut fixture, hunter),
        Some(WAND),
        "a melee spell breaks no auto-repeat"
    );
    assert!(cast(&mut fixture, hunter, SPARK, Some(hunter)));
    assert_eq!(
        armed_auto_repeat(&mut fixture, hunter),
        None,
        "a generic cast breaks the flagged spell running"
    );

    // The slot takes one spell, and the client hears the one it loses go.
    arm_auto_repeat(&mut fixture, hunter, WAND, mob);
    fixture.drain_packets(hunter);
    fixture.map().sim.cast.next_raw_cast = true;
    assert!(cast(&mut fixture, hunter, AUTO_SHOT, Some(mob)));
    assert_eq!(armed_auto_repeat(&mut fixture, hunter), Some(AUTO_SHOT));
    let cancelled = fixture.drain_packets(hunter).iter().any(|packet| {
        matches!(packet, Outgoing::Packet { opcode, .. }
            if *opcode == wire::server::session::cancel_auto_repeat().0)
    });
    assert!(cancelled, "SendAutoRepeatCancel");
}

/// An auto-repeat spell of `id` that lands an aura on its shooter, so a shot shows.
fn auto_repeat_shot(id: u32) -> SpellTemplate {
    let mut shot = self_aura(id, 0);
    shot.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    shot.casting_time_index = CAST_INSTANT;
    shot.range_index = RANGE_30;
    shot
}

/// Whether `shooter` will run the 0.5 s wind-up before its next shot.
fn winds_up(fixture: &mut TestMap, shooter: ObjectGuid) -> Option<bool> {
    fixture
        .map()
        .sim
        .melee
        .auto_repeat
        .get(&shooter)
        .map(|state| state.first_cast)
}

/// A plain channel waiting out its cast time holds the channel slot, not the generic one, whatever
/// bar shows it: the channel's own flags reach it, damage among them, and it holds a mover whatever
/// its `InterruptFlags` say. A second channel takes the slot from it even if it may run beside a
/// cast. Live: 30 channels have a cast time, Mind Control 605 and Ritual of Summoning 698 among them.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetCurrentContainer` (:6925-6934),
/// classic/src/game/Entities/Unit.cpp `Unit::InterruptOrDelaySpell` (:1291-1316),
/// `Unit::InterruptSpellsWithChannelFlags` (:4399-4403), `Unit::IsNonMeleeSpellCasted` (:4363-4375),
/// `Unit::SetCurrentCastedSpell` (:4250-4253)
#[tokio::test]
async fn a_timed_channel_holds_the_channel_slot_from_its_first_moment() {
    const RITUAL: u32 = 900_180;
    const BESIDE: u32 = 900_181;
    /// `AURA_INTERRUPT_FLAG_DAMAGE`.
    const INTERRUPT_DAMAGE: u32 = 0x2;
    /// `AURA_INTERRUPT_FLAG_TURNING`.
    const INTERRUPT_TURNING: u32 = 0x4;
    /// `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING`.
    const ALLOW_CAST_WHILE_CASTING: u32 = 0x80;
    let channel = |id: u32, flags: u32| {
        let mut channel = self_aura(id, 0);
        channel.attributes_ex = 0x4;
        channel.casting_time_index = CAST_3S;
        channel.duration_index = 6;
        channel.channel_interrupt_flags = flags;
        channel
    };
    let mut beside = channel(BESIDE, 0);
    beside.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        channel(RITUAL, INTERRUPT_DAMAGE | INTERRUPT_TURNING),
        beside,
    ]));
    let priest = mage(&mut fixture, &[RITUAL, BESIDE]);
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.position.x = 2.0;
    });
    let now = Instant::now();
    let channelling = |fixture: &mut TestMap| fixture.map().sim.cast.pending.contains_key(&priest);

    // Damage breaks it by the channel's flags, though its `InterruptFlags` are empty.
    assert!(cast(&mut fixture, priest, RITUAL, Some(priest)));
    assert!(channelling(&mut fixture), "it waits out its cast time");
    assert_eq!(fixture.map().channel_slot_spell(priest), Some(RITUAL));
    fixture
        .map()
        .spell_pushback(priest, mob, super::DamageKind::Direct, now);
    assert!(!channelling(&mut fixture), "the hit breaks it");

    // So does what breaks a channel by its flags.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&priest);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(cast(&mut fixture, priest, RITUAL, Some(priest)));
    fixture.map().break_spell_channel(priest, INTERRUPT_TURNING);
    assert!(!channelling(&mut fixture), "its flags reach it");

    // A new channel takes the slot, though it would run beside a generic cast.
    fixture.map().sim.cooldown_state.gcd_ready.remove(&priest);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    assert!(cast(&mut fixture, priest, RITUAL, Some(priest)));
    assert!(cast(&mut fixture, priest, BESIDE, Some(priest)));
    assert!(!channelling(&mut fixture), "the slot takes one");

    // It holds a creature in place with no `SPELL_INTERRUPT_FLAG_MOVEMENT` of its own.
    let caster = fixture.spawn_creature(|creature| creature.level = 60);
    fixture
        .map()
        .start_creature_cast(caster, RITUAL, caster, now, false, false)
        .expect("the channel starts");
    assert!(fixture.map().sim.cast.pending.contains_key(&caster));
    assert!(fixture.map().casting_holds_movement(caster));
}

/// What a script and a target pick ask of a unit is `IsNonMeleeSpellCasted(false)`, which counts an
/// auto-repeat spell and leaves out a triggered channel, not whether any channel runs.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsNonMeleeSpellCasted` (:4363-4381),
/// `Unit::MeetsSelectAttackingRequirement` (:12137)
#[tokio::test]
async fn a_triggered_channel_is_no_cast_to_a_script_or_a_target_pick() {
    const DRAIN: u32 = 900_190;
    let mut drain = self_aura(DRAIN, 0);
    drain.duration_index = 6;
    let mut fixture = channel_rows(TestMap::new().with_spells([drain]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let casting = |fixture: &mut TestMap| {
        let scripted = super::ScriptCtx::new(fixture.map(), caster).unit_is_casting(victim);
        let picked = fixture.map().meets_select_attacking_requirement(
            caster,
            victim,
            None,
            super::select_attacking::select_flag::CASTING,
            super::select_attacking::SelectParams::default(),
        );
        assert_eq!(scripted, picked, "both ask the same question");
        scripted
    };

    fixture
        .map()
        .start_spell_channel(victim, DRAIN, victim, true, &[], &[]);
    assert!(
        fixture.map().sim.cast.channels.contains_key(&victim),
        "the channel runs"
    );
    assert!(!casting(&mut fixture), "a triggered channel is no cast");

    fixture.map().stop_spell_channel(victim);
    fixture
        .map()
        .start_spell_channel(victim, DRAIN, victim, false, &[], &[]);
    assert!(casting(&mut fixture), "an untriggered one is");

    fixture.map().stop_spell_channel(victim);
    arm_auto_repeat(&mut fixture, victim, DRAIN, caster);
    assert!(casting(&mut fixture), "and so is an auto-repeat spell");
}

/// What holds a shot is `IsNonMeleeSpellCasted(false, false, true)`: an untriggered channel does,
/// as a cast on the bar does, and neither a triggered channel nor one that may run beside a cast.
/// A wand ends instead of waiting. A cast flagged to leave the auto-actions alone holds the shot
/// with no wind-up to pay, and leaves the wand running: the re-check that means is dead upstream,
/// see `UPSTREAM_BUGS.md` (The auto-repeat re-check for a cast that resets nothing always passes).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::_UpdateAutoRepeatSpell` (:4140-4153),
/// `Unit::IsNonMeleeSpellCasted` (:4343-4381)
#[tokio::test]
async fn a_cast_or_a_channel_holds_an_auto_repeat_as_the_reference_counts_them() {
    const SHOOT: u32 = 900_139;
    const WAND: u32 = 900_140;
    const DRAIN: u32 = 900_141;
    const BESIDE: u32 = 900_142;
    const BOLT: u32 = 900_143;
    const STEADY: u32 = 900_144;
    /// `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING`.
    const ALLOW_CAST_WHILE_CASTING: u32 = 0x80;
    /// `SPELL_ATTR_EX2_DO_NOT_RESET_COMBAT_TIMERS`.
    const DO_NOT_RESET_COMBAT_TIMERS: u32 = 0x0002_0000;
    /// `AURA_INTERRUPT_FLAG_MOVING`, what tells a wand from Auto Shot.
    const AURA_INTERRUPT_FLAG_MOVING: u32 = 0x8;
    let mut wand = auto_repeat_shot(WAND);
    wand.channel_interrupt_flags = AURA_INTERRUPT_FLAG_MOVING;
    let timed = |id: u32| {
        let mut channel = self_aura(id, 0);
        channel.duration_index = 6;
        channel
    };
    let mut beside = timed(BESIDE);
    beside.attributes_ex4 = ALLOW_CAST_WHILE_CASTING;
    let mut bolt = self_aura(BOLT, 0);
    bolt.casting_time_index = CAST_3S;
    let mut steady = self_aura(STEADY, 0);
    steady.casting_time_index = CAST_3S;
    steady.attributes_ex2 = DO_NOT_RESET_COMBAT_TIMERS;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        auto_repeat_shot(SHOOT),
        wand,
        timed(DRAIN),
        beside,
        bolt,
        steady,
    ]));
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    fixture.map().begin_attack(caster, victim, now);
    let on_the_bar = |fixture: &mut TestMap, spell: u32| {
        fixture.map().sim.cast.pending.remove(&caster);
        fixture.map().sim.cooldown_state.gcd_ready.remove(&caster);
        fixture.map().sim.cooldown_state.gcd_categories.clear();
        fixture
            .map()
            .start_creature_cast(caster, spell, caster, now, false, false)
            .expect("the cast starts");
        assert!(fixture.map().sim.cast.pending.contains_key(&caster));
    };

    // An untriggered channel holds the shot and winds it up again.
    fixture
        .map()
        .start_spell_channel(caster, DRAIN, caster, false, &[], &[]);
    arm_auto_repeat(&mut fixture, caster, SHOOT, victim);
    fixture.map().update_auto_repeat(later);
    assert!(
        !has_aura(&mut fixture, caster, SHOOT),
        "the channel holds it"
    );
    assert_eq!(winds_up(&mut fixture, caster), Some(true));
    fixture.map().sim.cast.channels.remove(&caster);

    // A triggered channel and one that may run beside a cast hold nothing.
    for (channel, triggered) in [(DRAIN, true), (BESIDE, false)] {
        fixture
            .map()
            .start_spell_channel(caster, channel, caster, triggered, &[], &[]);
        arm_auto_repeat(&mut fixture, caster, SHOOT, victim);
        fixture.map().update_auto_repeat(later);
        assert!(has_aura(&mut fixture, caster, SHOOT), "the shot goes");
        aura_state::remove_aura(fixture.map(), caster, SHOOT);
        fixture.map().sim.cast.channels.remove(&caster);
    }

    // A cast on the bar holds Auto Shot and ends a wand.
    on_the_bar(&mut fixture, BOLT);
    arm_auto_repeat(&mut fixture, caster, SHOOT, victim);
    fixture.map().update_auto_repeat(later);
    assert!(!has_aura(&mut fixture, caster, SHOOT), "the bar holds it");
    assert_eq!(winds_up(&mut fixture, caster), Some(true));
    arm_auto_repeat(&mut fixture, caster, WAND, victim);
    fixture.map().update_auto_repeat(later);
    assert_eq!(armed_auto_repeat(&mut fixture, caster), None, "a wand ends");

    // A flagged cast only holds them.
    on_the_bar(&mut fixture, STEADY);
    for spell in [SHOOT, WAND] {
        arm_auto_repeat(&mut fixture, caster, spell, victim);
        fixture.map().update_auto_repeat(later);
        assert!(!has_aura(&mut fixture, caster, spell), "the bar holds it");
        assert_eq!(armed_auto_repeat(&mut fixture, caster), Some(spell));
        assert_eq!(winds_up(&mut fixture, caster), Some(false), "no wind-up");
    }
}

/// `HandleAuraModSilence` walks the auto-repeat slot too, for a player and a creature alike: a spell
/// the silence prevents ends, and one it does not stands.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModSilence` (:2795-2799)
#[tokio::test]
async fn a_silence_stops_the_auto_repeat_spell_it_prevents() {
    const SHOOT: u32 = 900_145;
    const HUSHED: u32 = 900_146;
    const HUSH: u32 = 900_147;
    let mut hushed = auto_repeat_shot(HUSHED);
    hushed.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
    let mut hush = self_aura(HUSH, 0);
    hush.apply_aura = [auras::AURA_MOD_SILENCE, 0, 0];
    let mut fixture =
        channel_rows(TestMap::new().with_spells([auto_repeat_shot(SHOOT), hushed, hush.clone()]));
    let (creature, player) = creature_and_victim(&mut fixture, 1.0);

    for shooter in [creature, player] {
        let target = if shooter == player { creature } else { player };
        arm_auto_repeat(&mut fixture, shooter, SHOOT, target);
        aura_state::apply_spell_auras(
            fixture.map(),
            shooter,
            shooter,
            &hush,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            armed_auto_repeat(&mut fixture, shooter),
            Some(SHOOT),
            "it does not prevent this one"
        );
        aura_state::remove_aura(fixture.map(), shooter, HUSH);

        arm_auto_repeat(&mut fixture, shooter, HUSHED, target);
        aura_state::apply_spell_auras(
            fixture.map(),
            shooter,
            shooter,
            &hush,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(armed_auto_repeat(&mut fixture, shooter), None, "it stops");
        aura_state::remove_aura(fixture.map(), shooter, HUSH);
    }
}

/// `Uncharm` empties a freed creature's hands whether it was attacking or not: `AttackStop(true,
/// true)` takes the cast, then the auto-repeat and the melee slot go by name. A freed player has only
/// the `AttackStop(true, true)`, so a swing spell he holds with no attack running stands.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Uncharm` (:11616-11618, :11647),
/// `Unit::AttackStop` (:6344-6346)
#[tokio::test]
async fn an_uncharm_empties_the_freed_units_cast_slots() {
    const STRIKE: u32 = 900_148;
    const SHOOT: u32 = 900_149;
    const BOLT: u32 = 900_150;
    let mut bolt = self_aura(BOLT, 0);
    bolt.casting_time_index = CAST_3S;
    let mut fixture = channel_rows(TestMap::new().with_spells([
        creature_strike(STRIKE, CAST_INSTANT),
        auto_repeat_shot(SHOOT),
        bolt,
    ]));
    let (creature, player) = creature_and_victim(&mut fixture, 1.0);
    let master = fixture.spawn_player(|_| {});
    let now = Instant::now();

    // Holding a swing spell and a shot, with no attack running.
    fixture.map().take_charm_of(master, creature, false, &[]);
    fixture
        .map()
        .start_creature_cast(creature, STRIKE, creature, now, false, false)
        .expect("the swing spell starts");
    arm_auto_repeat(&mut fixture, creature, SHOOT, player);
    fixture.map().uncharm(creature);
    assert!(
        !fixture.map().sim.cast.melee_slot.contains_key(&creature),
        "InterruptSpell(CURRENT_MELEE_SPELL)"
    );
    assert_eq!(armed_auto_repeat(&mut fixture, creature), None);

    // A cast on the bar goes with `AttackStop`'s `includingCast`.
    fixture.map().take_charm_of(master, creature, false, &[]);
    fixture.map().sim.cooldown_state.gcd_ready.remove(&creature);
    fixture.map().sim.cooldown_state.gcd_categories.clear();
    fixture
        .map()
        .start_creature_cast(creature, BOLT, creature, now, false, false)
        .expect("the cast starts");
    assert!(fixture.map().sim.cast.pending.contains_key(&creature));
    fixture.map().uncharm(creature);
    assert!(!fixture.map().sim.cast.pending.contains_key(&creature));

    // A freed player keeps a swing spell he was not attacking with.
    fixture.map().take_charm_of(master, player, false, &[]);
    fixture.map().sim.melee.next_swing_spell.insert(
        player,
        super::melee_state::QueuedSwing {
            spell: STRIKE,
            cost: 0,
            target: player,
        },
    );
    fixture.map().uncharm(player);
    assert!(
        fixture
            .map()
            .sim
            .melee
            .next_swing_spell
            .contains_key(&player),
        "no melee arm for a player"
    );
}

/// A shot is a `Spell` of its own and no triggered one: `TRIGGERED_AUTOREPEAT` is not
/// `TRIGGERED_OLD_TRIGGERED`. It announces itself with `SMSG_SPELL_START`, no combat log hides its
/// `SMSG_SPELL_GO`, it ends the auras a cast's start ends, and all of `CheckCast(true)` stands
/// between it and going off: a refusal is reported and ends the loop.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::_UpdateAutoRepeatSpell` (:4205-4213),
/// classic/src/game/Spells/Spell.cpp `Spell::Spell` (:432, :471), `Spell::SpellStart` (:3013-3019),
/// `Spell::Prepare` (:3040-3046, :3079), `Spell::SendSpellGo` (:3948), `Spell::CheckCast` (:5110)
#[tokio::test]
async fn an_auto_repeat_shot_is_a_cast_of_its_own() {
    const SHOOT: u32 = 900_153;
    const SHADOWMELD: u32 = 20_580;
    const MOUNT: u32 = 900_154;
    let mut shot = nuke(SHOOT);
    shot.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
    shot.casting_time_index = CAST_INSTANT;
    shot.mana_cost = 0;
    let mut mount = self_aura(MOUNT, 0);
    mount.apply_aura = [auras::AURA_MOUNTED, 0, 0];
    let mut fixture =
        channel_rows(TestMap::new().with_spells([shot, self_aura(SHADOWMELD, 0x4), mount]));
    let hunter = mage(&mut fixture, &[SHOOT]);
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = FOE_TEMPLATE;
        creature.level = 60;
        creature.max_health = 100_000;
        creature.health = 100_000;
        creature.position.x = 10.0;
    });
    fixture.map().sim.selections.insert(hunter, mob);
    cast_state::execute_cast(
        fixture.map(),
        hunter,
        SHADOWMELD,
        hunter,
        0,
        None,
        None,
        true,
    );
    assert!(has_aura(&mut fixture, hunter, SHADOWMELD));
    fixture.drain_packets(hunter);

    arm_auto_repeat(&mut fixture, hunter, SHOOT, mob);
    let at = Instant::now() + Duration::from_secs(1);
    fixture.map().update_auto_repeat(at);

    let packets = fixture.drain_packets(hunter);
    let sent: Vec<_> = packets
        .iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, .. } => Some(*opcode),
            _ => None,
        })
        .collect();
    assert!(
        sent.contains(&wire::opcodes::SMSG_SPELL_START),
        "every shot announces itself: {sent:x?}"
    );
    let flags = packets.iter().find_map(|packet| match packet {
        Outgoing::Packet { opcode, body } if *opcode == wire::opcodes::SMSG_SPELL_GO => {
            match wire::messages::parse_server(opcode.get(), body) {
                Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == SHOOT => {
                    Some(go.cast_flags)
                }
                _ => None,
            }
        }
        _ => None,
    });
    assert_eq!(
        flags.map(|flags| flags & wire::server::spell_cast::CAST_FLAG_HIDDEN_COMBATLOG),
        Some(0),
        "the shot goes off, and the combat log shows it"
    );
    assert!(
        !has_aura(&mut fixture, hunter, SHADOWMELD),
        "a shot ends what a cast's start ends"
    );
    assert_eq!(armed_auto_repeat(&mut fixture, hunter), Some(SHOOT));

    // A mount the next shot's `CheckCast` refuses ends the loop, and the client hears why.
    cast_state::execute_cast(fixture.map(), hunter, MOUNT, hunter, 0, None, None, true);
    fixture.drain_packets(hunter);
    arm_auto_repeat(&mut fixture, hunter, SHOOT, mob);
    fixture.map().update_auto_repeat(at);
    assert_eq!(
        last_failure(&mut fixture, hunter),
        Some(Reason::NOT_MOUNTED.get())
    );
    assert_eq!(armed_auto_repeat(&mut fixture, hunter), None);
}

/// A shot of `TRIGGERED_AUTOREPEAT` asks `GetSpellCastTime` with a `Spell` behind it, which is what
/// spares an auto-repeat spell the ranged slot's half second: it goes off the moment it fires, with
/// nothing left to land later. One with a cast time of its own is never cast at all: `Spell::update`
/// passes over an auto-repeat spell, and the shots go on coming.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:147-149),
/// classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3083), `Spell::update` (:3568)
#[tokio::test]
async fn an_auto_repeat_shot_goes_off_at_once_or_not_at_all() {
    const SHOOT: u32 = 900_151;
    const TIMED: u32 = 900_152;
    /// `SPELL_ATTR_USES_RANGED_SLOT`.
    const USES_RANGED_SLOT: u32 = 0x2;
    let ranged = |id: u32, casting_time_index: u32| {
        let mut shot = auto_repeat_shot(id);
        shot.attributes = USES_RANGED_SLOT;
        shot.casting_time_index = casting_time_index;
        shot
    };
    let mut fixture = channel_rows(
        TestMap::new().with_spells([ranged(SHOOT, CAST_INSTANT), ranged(TIMED, CAST_3S)]),
    );
    let (caster, victim) = creature_and_victim(&mut fixture, 1.0);
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    fixture.map().begin_attack(caster, victim, now);

    arm_auto_repeat(&mut fixture, caster, SHOOT, victim);
    fixture.map().update_auto_repeat(later);
    assert!(
        fixture.map().sim.cast.delayed_triggered.is_empty(),
        "no half second to wait out"
    );
    assert!(has_aura(&mut fixture, caster, SHOOT), "the shot is off");

    arm_auto_repeat(&mut fixture, caster, TIMED, victim);
    fixture.map().update_auto_repeat(later);
    complete(&mut fixture, now + Duration::from_secs(10));
    assert!(
        fixture.map().sim.cast.delayed_triggered.is_empty(),
        "nothing waits to land"
    );
    assert!(!has_aura(&mut fixture, caster, TIMED), "it never lands");
    assert_eq!(
        armed_auto_repeat(&mut fixture, caster),
        Some(TIMED),
        "`SpellStart` answered OK, so the slot stands"
    );
}

/// Eating Barbecued Buzzard Wing from the bags (5007, its live row): the eater sits, and the
/// food's ten-second periodic trigger makes them Well Fed (19709) while they keep eating.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell` (the food's
/// `SPELL_AURA_PERIODIC_TRIGGER_SPELL` casting the Well Fed buff on its holder).
#[tokio::test]
async fn eating_buzzard_wings_from_the_bags_makes_the_eater_well_fed() {
    const FOOD_ITEM: u32 = 4457;
    const FOOD: u32 = 5007;
    const WELL_FED: u32 = 19709;
    const DURATION_27S: u32 = 205;
    const DURATION_15M: u32 = 347;
    // Mirror `FoodAnimation` (`spell_food_animation`, bound to 5007 in `vanilla.spell_scripts`):
    // a heartbeat-only `AuraScript` must not suppress the food's Well Fed periodic trigger.
    struct HeartbeatOnlyFoodScript;
    impl crate::scripts::AuraScript for HeartbeatOnlyFoodScript {
        fn on_heartbeat(&self, _ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {}
    }
    let mut food = SpellTemplate::test_zeroed();
    food.id = FOOD;
    food.category = 11;
    food.category_recovery_ms = 60_000;
    food.attributes = 0x1800_0100;
    food.attributes_ex2 = 0x8000_0000;
    food.aura_interrupt_flags = 0x0004_0080;
    food.duration_index = DURATION_27S;
    food.effect = [6, 6, 0];
    food.apply_aura = [84, 23, 0];
    food.effect_trigger_spell = [0, WELL_FED, 0];
    food.amplitude = [0, 10_000, 0];
    food.implicit_target_a = [1, 1, 0];
    let mut well_fed = SpellTemplate::test_zeroed();
    well_fed.id = WELL_FED;
    well_fed.attributes = 0x0800_0100;
    well_fed.attributes_ex2 = 0x8000_0000;
    well_fed.duration_index = DURATION_15M;
    well_fed.effect = [6, 6, 0];
    well_fed.apply_aura = [29, 29, 0];
    well_fed.implicit_target_a = [1, 1, 0];
    well_fed.base_points = [7, 7, 0];
    well_fed.base_dice = [1, 1, 0];
    well_fed.misc_value = [2, 4, 0];
    let mut fixture = TestMap::new()
        .with_aura_scripts([(
            FOOD,
            Box::new(HeartbeatOnlyFoodScript) as Box<dyn crate::scripts::AuraScript>,
        )])
        .with_dbc(|dbc| {
            for (id, ms) in [(DURATION_27S, 27_000), (DURATION_15M, 900_000)] {
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(id),
                        duration: ms,
                        duration_per_level: 0,
                        max_duration: ms,
                    },
                );
            }
        })
        .with_spells([food.clone(), well_fed.clone()]);
    // The live `spell_group` rows: Food (1) and Well Fed (3), both rule 1 (unique).
    let unique = |id: u32| spells::SpellGroupData {
        mask: 1_u64 << (id - 1),
        rule: spells::SpellGroupRule::Unique,
    };
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([food, well_fed])
            .with_spell_groups([(FOOD, unique(1)), (WELL_FED, unique(3))]),
    );
    let eater = mage(&mut fixture, &[]);
    let mut wings = stack(1, FOOD_ITEM, 23, 5);
    wings.spell_charges = -1;
    let wings_guid = wings.guid;
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(eater) {
        player.items.push(wings);
    }

    assert!(begin_cast(
        fixture.map(),
        eater,
        FOOD,
        None,
        Some(ItemCast {
            item: wings_guid,
            base_charges: -1,
        }),
        None,
        None,
    ));
    let start = Instant::now();
    for tick in 1..=24 {
        aura_state::process_auras(fixture.map(), start + Duration::from_millis(500 * tick));
    }

    assert!(has_aura(&mut fixture, eater, FOOD), "still eating");
    assert!(
        has_aura(&mut fixture, eater, WELL_FED),
        "well fed after ten seconds"
    );
}

/// A bot stands still for its cast-time spell (S, 2026-12-06: "some caster bots move while
/// casting"). A bot has no client to cancel the cast when it moves, so the server has to hold it:
/// a point leg its brain asks for mid-cast is not launched, a leg already in flight when the cast
/// begins is stopped where the bot stands, and both go out once the cast is over.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp `PlayerbotAI::CastSpell`
/// (the bot stops for a cast-time spell)
#[tokio::test]
async fn a_casting_bot_takes_no_point_leg_until_the_cast_ends() {
    const BOLT: u32 = 900_181;
    let mut bolt = nuke(BOLT);
    bolt.interrupt_flags = spells::SPELL_INTERRUPT_FLAG_MOVEMENT;
    let mut fixture = dbc_rows(TestMap::new().with_spells([bolt]));
    let caster = mage(&mut fixture, &[BOLT]);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(caster) {
        player.is_bot = true;
    }
    // No navmesh here: the bot walks the straight line.
    fixture.map().sim.ignore_mmap.insert(caster);
    let foe = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 50_000;
        creature.health = 50_000;
        creature.position.x = 5.0;
    });
    let has_leg = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&caster)
            .is_some_and(crate::motion::motion_master::MotionMaster::has_spline)
    };
    let away = |fixture: &mut TestMap| {
        let at = fixture
            .map()
            .sim
            .map
            .get(caster)
            .map(Entity::position)
            .expect("the bot is on the map");
        wire::Vector3d {
            x: at.x - 20.0,
            y: at.y,
            z: at.z,
        }
    };
    let start = Instant::now();
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));

    // Act: the brain asks for a move mid-cast.
    let dest = away(&mut fixture);
    fixture.map().start_bot_move(caster, dest, &[]);

    // Assert: no leg while the bar runs.
    assert!(!has_leg(&mut fixture), "a casting bot starts no leg");

    // Act: the cast ends, and the brain asks again.
    complete(&mut fixture, start + Duration::from_secs(4));
    assert!(!fixture.map().sim.cast.pending.contains_key(&caster));
    fixture.map().start_bot_move(caster, dest, &[]);

    // Assert: now it walks.
    assert!(
        has_leg(&mut fixture),
        "the move goes out once the cast is over"
    );

    // Act: a fresh cast begins while that leg is in flight, and the movers tick.
    assert!(cast(&mut fixture, caster, BOLT, Some(foe)));
    let now = Instant::now();
    super::motion_state::update_motion(fixture.map(), now, false);

    // Assert: the leg is stopped for the cast.
    assert!(
        !has_leg(&mut fixture),
        "a leg in flight stops when the cast begins"
    );
}
