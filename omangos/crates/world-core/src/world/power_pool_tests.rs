//! Power pools addressed by type: `Unit::GetPower(Powers)` / `SetPower(Powers, …)` read and write
//! the pool a spell or script NAMES, and `GetPowerType()` is the pool a unit is using right now —
//! a druid's form decides it, not its class.

use super::harness::TestMap;
use super::{POWER_ENERGY, POWER_MANA, POWER_RAGE};
use crate::entities::Entity;
use crate::spells;

/// `CLASS_DRUID`.
const DRUID: u8 = 11;

/// A level-40 druid with 1000 of 1000 mana, 300 rage and 60 energy, in `form`.
fn druid(fixture: &mut TestMap, form: u8) -> shared::ObjectGuid {
    fixture.spawn_player(|player| {
        player.class = DRUID;
        player.race = 1;
        player.level = 40;
        player.power = 1000;
        player.max_power = 1000;
        player.off_power = [300, 60];
        player.shapeshift_form = form;
    })
}

fn pools(fixture: &mut TestMap, who: shared::ObjectGuid) -> (u32, u32, u32) {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => (
            p.power_of(POWER_MANA),
            p.power_of(POWER_RAGE),
            p.power_of(POWER_ENERGY),
        ),
        _ => (0, 0, 0),
    }
}

/// A bot brain reads its resources through `unit_state`: `Cmp(SelfEnergy, Above(40))` holds only
/// when the reported power type is energy. A druid in Cat Form is using its ENERGY
/// (`GetPowerType()`); the port reported the class's mana, so a cat bot never saw any energy and
/// never weighed Claw or Shred against the pool the cast gate charges.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::GetPowerType` / `GetPower`, set by
/// classic/src/game/Entities/Player.cpp `Player::InitDataForForm`
#[tokio::test]
async fn a_cat_form_bot_sees_its_energy_as_its_power() {
    let mut fixture = TestMap::new();
    let cat = druid(&mut fixture, spells::FORM_CAT);

    let state = fixture
        .map()
        .sim
        .unit_state(cat.raw())
        .map(|state| (state.power_type, state.power, state.max_power));

    assert_eq!(state, Some((3, 60, 100)), "energy, 60 of 100");
}

/// Execute-damage zeroes the warrior's RAGE (`SetPower(POWER_RAGE, 0)`) and a Moam-style reset its
/// MANA: a script names the pool. The port's `set_unit_power` wrote whichever single pool it
/// modelled for the class, so on a druid it would have zeroed the mana bar instead.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetPower(Powers, uint32)`
#[tokio::test]
async fn a_script_writes_the_pool_it_names() {
    let mut fixture = TestMap::new();
    let bear = druid(&mut fixture, spells::FORM_BEAR);

    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me: bear,
    };
    assert_eq!(ctx.unit_power(bear, POWER_RAGE), 300);
    ctx.set_unit_power(bear, POWER_RAGE, 0);

    assert_eq!(
        pools(&mut fixture, bear),
        (1000, 0, 60),
        "only the rage pool emptied"
    );
}

/// `SPELL_EFFECT_POWER_DRAIN` of MANA does nothing to a unit using another pool — a druid in Bear
/// Form (`GetPowerType() != powerType`). The port read the class's mana as the target's one pool
/// and drained it.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain`
/// (`if (unitTarget->GetPowerType() != powerType && powerType != POWER_HAPPINESS) return;`)
#[tokio::test]
async fn a_mana_drain_takes_nothing_from_a_bear() {
    /// `SPELL_EFFECT_POWER_DRAIN`.
    const POWER_DRAIN: i32 = 8;
    /// The druids' faction (race 1), and the drainer's, hostile to it: a triggered drain still
    /// passes `CheckCast`'s `TARGET_UNIT_ENEMY` arm, which needs a unit its caster may attack.
    const DRUIDS: u32 = 1;
    const FOES: u32 = 2;
    let mut drain = spells::SpellTemplate::test_zeroed();
    drain.id = 9101;
    drain.effect = [POWER_DRAIN, 0, 0];
    drain.misc_value = [POWER_MANA, 0, 0];
    drain.base_points = [199, 0, 0];
    drain.implicit_target_a = [spells::TARGET_UNIT_ENEMY, 0, 0];
    let mut fixture = TestMap::new().with_spells([drain]).with_dbc(|dbc| {
        dbc.push_faction_template(DRUIDS, 10, 0b01, 0b01, 0b10);
        dbc.push_faction_template(FOES, 20, 0b10, 0b10, 0b01);
        dbc.push_race(1, 0, 0, DRUIDS);
    });
    let bear = druid(&mut fixture, spells::FORM_BEAR);
    let warlock = fixture.spawn_creature(|creature| creature.faction = FOES);

    super::cast_state::execute_cast(fixture.map(), warlock, 9101, bear, 0, None, None, true);

    assert_eq!(
        pools(&mut fixture, bear).0,
        1000,
        "the bear's mana is untouched"
    );

    // The same drain on a caster-form druid takes the mana it is using.
    let caster = druid(&mut fixture, 0);
    super::cast_state::execute_cast(fixture.map(), warlock, 9101, caster, 0, None, None, true);
    assert!(
        pools(&mut fixture, caster).0 < 1000,
        "a caster-form druid is using its mana, so the drain takes it"
    );
}
