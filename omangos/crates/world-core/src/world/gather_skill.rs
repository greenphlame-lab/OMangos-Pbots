//! The gathering skill-up chance curve, extracted from [`MapState`](super::MapState).
//!
//! `Player::UpdateGatherSkill` picks a per-mille chance off the node's difficulty band, multiplies
//! it by the caller's multiplier (elite corpses skin at double chance), and — for mining and
//! skinning only — halves it once per `SkillChance.{Mining,Skinning}Steps` skill points. The map
//! keeps the roll and the `SetSkill` write; this slice owns the pure arithmetic so the bands and
//! the halving are testable without a world.

use crate::config::SkillChance;

/// The skill bands a gathering node is graded against, from the node's own requirement.
/// upstream: `SkillGainChance(SkillValue, RedLevel + 100, RedLevel + 50, RedLevel + 25)`.
struct DifficultyBands {
    /// At or above this the node is grey.
    grey: u32,
    /// At or above this (and below grey) the node is green.
    green: u32,
    /// At or above this (and below green) the node is yellow; below it, orange.
    yellow: u32,
}

impl DifficultyBands {
    /// upstream: the `RedLevel == 1` nudge in `Player::UpdateGatherSkill` — "stuff that starts at 1
    /// should stop at 105 not 101" — followed by the `+100/+50/+25` band offsets.
    fn for_node(red: u32) -> Self {
        let red = if red == 1 { 5 } else { red };
        Self {
            grey: red + 100,
            green: red + 50,
            yellow: red + 25,
        }
    }
}

/// The per-mille chance that opening a node at `value` skill pays a skill point. `red` is the
/// node's required skill, `multiplier` the caller's weighting (2 for an elite corpse, else 1), and
/// `halving_steps` the skill-points-per-halving from `SkillChance.MiningSteps` /
/// `SkillChance.SkinningSteps` — `0` disables the halving, and every skill other than mining and
/// skinning passes `0` because the reference only halves those two.
///
/// A halving that would shift the chance out of the register yields `0`: the reference's `>>` is
/// undefined once `SkillValue / steps` reaches the width of the value, and every such shift means
/// "so unlikely it never lands", which is what `0` says here without the undefined behaviour.
///
/// upstream: `Player::UpdateGatherSkill` + `SkillGainChance` (Player.cpp).
pub(crate) fn gather_skill_up_chance(
    value: u32,
    red: u32,
    multiplier: u32,
    halving_steps: u32,
    chances: &SkillChance,
) -> u32 {
    let bands = DifficultyBands::for_node(red);
    // upstream: `SkillChance.{Orange,Yellow,Green,Grey}` are percentages; the curve is per-mille.
    let banded = match value {
        v if v >= bands.grey => chances.grey * 10,
        v if v >= bands.green => chances.green * 10,
        v if v >= bands.yellow => chances.yellow * 10,
        _ => chances.orange * 10,
    };
    let chance = banded * multiplier;
    // upstream: `chance >> (SkillValue / steps)`, skipped entirely when the step count is 0.
    let Some(shift) = value.checked_div(halving_steps) else {
        return chance;
    };
    chance.checked_shr(shift).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::gather_skill_up_chance;
    use crate::config::SkillChance;
    use crate::entities::{self, SkillRank};
    use crate::world::harness::TestMap;
    use shared::ObjectGuid;

    /// The stock `mangosd.conf` chances: orange always, yellow 75%, green 25%, grey never.
    fn stock() -> SkillChance {
        SkillChance::default()
    }

    /// A node's requirement grades it: orange under `red + 25`, then yellow, green, and grey.
    #[test]
    fn a_nodes_requirement_grades_its_bands() {
        // Arrange: a requirement of 100 puts the bands at 125 (yellow), 150 (green), 200 (grey).
        let chances = stock();

        // Act / Assert
        assert_eq!(
            gather_skill_up_chance(124, 100, 1, 0, &chances),
            1000,
            "orange"
        );
        assert_eq!(
            gather_skill_up_chance(125, 100, 1, 0, &chances),
            750,
            "yellow"
        );
        assert_eq!(
            gather_skill_up_chance(150, 100, 1, 0, &chances),
            250,
            "green"
        );
        assert_eq!(gather_skill_up_chance(200, 100, 1, 0, &chances), 0, "grey");
    }

    /// A node that starts at 1 stops paying at 105, not at 101 — the reference nudges `red` to 5.
    ///
    /// Mutation-checked: dropping the nudge fails this test and only this test.
    #[test]
    fn a_node_starting_at_one_stops_paying_at_a_hundred_and_five() {
        // Arrange
        let chances = stock();

        // Act / Assert: 104 is still green; without the nudge it would already be grey.
        assert_eq!(gather_skill_up_chance(104, 1, 1, 0, &chances), 250);
        assert_eq!(gather_skill_up_chance(105, 1, 1, 0, &chances), 0);
    }

    /// An elite corpse skins at double chance — the multiplier scales the banded chance.
    ///
    /// Mutation-checked: dropping the `* multiplier` fails this test and only this test.
    #[test]
    fn an_elite_multiplier_doubles_the_banded_chance() {
        // Arrange: skill 80 against a requirement of 50 is yellow (bands 75/100/150).
        let chances = stock();

        // Act / Assert
        assert_eq!(gather_skill_up_chance(80, 50, 1, 0, &chances), 750);
        assert_eq!(gather_skill_up_chance(80, 50, 2, 0, &chances), 1500);
    }

    /// `SkillChance.MiningSteps` halves the chance once per that many skill points; `0` is off.
    #[test]
    fn the_halving_steps_halve_the_chance_per_step() {
        // Arrange: 75-point steps, the reference's documented example.
        let chances = stock();

        // Act / Assert: 1-74 undecreased, 75-149 halved, 150-224 quartered.
        assert_eq!(gather_skill_up_chance(74, 200, 1, 75, &chances), 1000);
        assert_eq!(gather_skill_up_chance(75, 200, 1, 75, &chances), 500);
        assert_eq!(gather_skill_up_chance(150, 200, 1, 75, &chances), 250);
        // Zero steps is the off switch, not a division by zero.
        assert_eq!(gather_skill_up_chance(150, 200, 1, 0, &chances), 1000);
    }

    /// A halving step small enough to shift the chance out of the register yields no chance at all,
    /// rather than the reference's undefined `>>` (or a panic).
    ///
    /// Mutation-checked: `unwrap_or(chance)` in place of `unwrap_or(0)` fails this test and only
    /// this test; forcing the step count to `0` fails it together with
    /// [`the_halving_steps_halve_the_chance_per_step`], and nothing else.
    #[test]
    fn an_absurd_halving_step_yields_no_chance() {
        // Arrange: one halving per skill point at 300 skill is a 300-place shift.
        let chances = stock();

        // Act
        let chance = gather_skill_up_chance(300, 400, 1, 1, &chances);

        // Assert
        assert_eq!(chance, 0);
    }

    /// `SKILL_HERBALISM`. upstream: classic/src/game/Globals/SharedDefines.h.
    const SKILL_HERBALISM: u16 = 182;
    /// `LOCKTYPE_HERBALISM` — the `Lock.dbc` way a herb node's Herb Gathering cast matches.
    const LOCKTYPE_HERBALISM: i32 = 2;
    /// The `Lock.dbc` row the fixture's herb node points at.
    const HERB_LOCK: u32 = 4242;
    /// The node's required herbalism — the `red` level its difficulty bands hang off.
    const HERB_REQUIREMENT: i32 = 100;

    /// A herb node and a herbalist whose skill sits `over` points above the node's requirement.
    ///
    /// The chances are set so the bands decide outright: orange and yellow always pay, green and
    /// grey never. A gathering roll is not a coin flip in this fixture, so the assertions below
    /// pin *which band the opener falls in* with no false-pass probability — the shape of the
    /// curve inside each band is pinned by the pure tests above.
    fn a_herbalist_at(over: u16) -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.push_lock(HERB_LOCK, 2, HERB_REQUIREMENT))
            .with_config(|config| {
                config.skill_chance.orange = 100;
                config.skill_chance.yellow = 100;
                config.skill_chance.green = 0;
                config.skill_chance.grey = 0;
            });
        let node = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::CHEST;
            object.data[0] = HERB_LOCK;
        });
        let value = u16::try_from(HERB_REQUIREMENT).unwrap_or(0) + over;
        let herbalist = fixture.spawn_player(|player| {
            player.skills.push(SkillRank {
                skill: SKILL_HERBALISM,
                value,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        (fixture, herbalist, node)
    }

    /// The herbalism value the fixture's player ended on.
    fn herbalism_of(fixture: &mut TestMap, who: ObjectGuid) -> u16 {
        match fixture.map().sim.map.get(who) {
            Some(entities::Entity::Player(player)) => player
                .skills
                .iter()
                .find(|rank| rank.skill == SKILL_HERBALISM)
                .map_or(0, |rank| rank.value),
            _ => 0,
        }
    }

    /// Picking a herb inside the paying bands raises herbalism — the gathering skill-up the whole
    /// `Lock.dbc` skill gate exists to pay.
    ///
    /// upstream: `Spell::CheckCast` → `GameObject::IsInSkillupList` → `Player::UpdateGatherSkill`.
    #[tokio::test]
    async fn picking_a_herb_inside_the_paying_bands_raises_herbalism() {
        // Arrange: 30 over the requirement is yellow (the band runs from +25 to +50), and being
        // more than 25 over also clears the gate's own `irand(skill-25, skill+37)` roll outright.
        let (mut fixture, herbalist, node) = a_herbalist_at(30);

        // Act
        fixture.map().open_lock(herbalist, node, LOCKTYPE_HERBALISM);

        // Assert
        assert_eq!(
            herbalism_of(&mut fixture, herbalist),
            u16::try_from(HERB_REQUIREMENT).unwrap_or(0) + 31,
            "a yellow herb pays a point"
        );
    }

    /// The same herb, the same opener, 25 points further on: the node has gone green and pays
    /// nothing. The band is what decides, not the fact that the node opened.
    ///
    /// Mutation-checked: pinning `MapState::gather_skill_up`'s chance at `1000` instead of asking
    /// [`gather_skill_up_chance`] fails this test and only this test.
    ///
    /// upstream: `SkillGainChance`'s `GreenLevel` arm — `SkillChance.Green`.
    #[tokio::test]
    async fn picking_a_herb_that_has_gone_green_pays_nothing() {
        // Arrange: 55 over the requirement is green (the band runs from +50 to +100).
        let (mut fixture, herbalist, node) = a_herbalist_at(55);

        // Act
        fixture.map().open_lock(herbalist, node, LOCKTYPE_HERBALISM);

        // Assert
        assert_eq!(
            herbalism_of(&mut fixture, herbalist),
            u16::try_from(HERB_REQUIREMENT).unwrap_or(0) + 55,
            "a green herb is practice, not progress"
        );
    }

    /// A node only ever pays once, however many times it is opened.
    ///
    /// Mutation-checked: opening the `IsInSkillupList` gate unconditionally fails this test and
    /// only this test.
    ///
    /// upstream: `GameObject::IsInSkillupList` / `AddToSkillupList`.
    #[tokio::test]
    async fn a_node_pays_its_skill_up_only_once() {
        // Arrange
        let (mut fixture, herbalist, node) = a_herbalist_at(30);

        // Act: open it twice.
        fixture.map().open_lock(herbalist, node, LOCKTYPE_HERBALISM);
        fixture.map().open_lock(herbalist, node, LOCKTYPE_HERBALISM);

        // Assert: one point, not two.
        assert_eq!(
            herbalism_of(&mut fixture, herbalist),
            u16::try_from(HERB_REQUIREMENT).unwrap_or(0) + 31
        );
    }

    /// The once-per-spawn record is per PLAYER: a second gatherer on a node the first already
    /// skilled up on still earns their own point — and the first, opening it again after the
    /// node's loot has been refilled (a mining vein's second, third… swing), earns nothing more.
    ///
    /// upstream: `GameObject::m_SkillupSet` holds player guids; `Loot::Release`'s vein refill
    /// (`Clear` + `FillLoot` + `GO_READY`) does not touch it.
    #[tokio::test]
    async fn the_skill_up_is_once_per_player_and_survives_a_refill() {
        // Arrange
        let (mut fixture, first, node) = a_herbalist_at(30);
        let value = u16::try_from(HERB_REQUIREMENT).unwrap_or(0) + 30;
        let second = fixture.spawn_player(|player| {
            player.skills.push(SkillRank {
                skill: SKILL_HERBALISM,
                value,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });

        // Act: the first opens it, the node refills (its loot is re-rolled), both open it.
        fixture.map().open_lock(first, node, LOCKTYPE_HERBALISM);
        fixture.map().sim.loot_state.loot.remove(&node);
        fixture.map().open_lock(first, node, LOCKTYPE_HERBALISM);
        fixture.map().open_lock(second, node, LOCKTYPE_HERBALISM);

        // Assert
        assert_eq!(
            herbalism_of(&mut fixture, first),
            value + 1,
            "one point for the first gatherer, however often the node refills"
        );
        assert_eq!(
            herbalism_of(&mut fixture, second),
            value + 1,
            "the second gatherer earns their own point"
        );
    }
}
