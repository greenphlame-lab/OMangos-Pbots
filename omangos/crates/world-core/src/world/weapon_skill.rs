//! The equipped-weapon and defense skill values the melee hit table measures its skill difference
//! with: `Unit::GetWeaponSkillValue`, `Unit::GetDefenseSkillValue`, and the
//! `Player::GetWeaponForAttack` gate that stands in front of the first.
//!
//! These live apart from [`super::combat_math`] because they are the one place the hit table reaches
//! back into the attacker's *inventory and skill book* rather than into pure arithmetic — a broken
//! weapon, a shapeshift, a disarm, or a +weapon-skill enchant all change the number the table reads.

use crate::combat::skill_max_for_level;
use crate::entities::{OwnedItem, Player};

use super::WeaponAttackType;

/// `ITEM_CLASS_WEAPON`. upstream: classic/src/game/Server/ItemPrototype.h `ITEM_CLASS_WEAPON`.
const ITEM_CLASS_WEAPON: u8 = 2;

/// `SKILL_UNARMED` — the line a bare-handed (or fist-weapon) swing measures.
/// upstream: classic/src/game/Globals/SharedDefines.h `SKILL_UNARMED`.
const SKILL_UNARMED: u16 = 162;

/// `SKILL_DEFENSE` — the line every avoidance band measures the victim with.
/// upstream: classic/src/game/Globals/SharedDefines.h `SKILL_DEFENSE`.
const SKILL_DEFENSE: u16 = 95;

/// `SKILL_FISHING` — a fishing pole really is swung on the fishing line, which is why beating a
/// mob with one is as good (or as bad) as your fishing skill.
/// upstream: classic/src/game/Globals/SharedDefines.h `SKILL_FISHING`.
const SKILL_FISHING: u16 = 356;

/// Whether a shapeshift form overrides the wearer's attack speed, which is upstream's proxy for
/// "this form does not use the held weapon at all": cat, bear and dire bear. Every other form —
/// including the warrior stances, moonkin and travel form — keeps swinging the weapon.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsAttackSpeedOverridenShapeShift`
/// (`FORM_CAT` 0x01 / `FORM_BEAR` 0x05 / `FORM_DIREBEAR` 0x08), read by
/// classic/src/game/Entities/Unit.h `Unit::CanUseEquippedWeapon`.
pub(crate) const fn form_overrides_attack_speed(form: u8) -> bool {
    matches!(form, 0x01 | 0x05 | 0x08)
}

/// The skill line an item is *swung* on, exactly as the reference's weapon-subclass table reads it:
/// `0` for the four weapon subclasses that have no line at all (9, 11, 12 and 14 — "Miscellaneous"
/// weapons like Jang'thraze), [`SKILL_FISHING`] for a fishing pole (subclass 20),
/// [`SKILL_UNARMED`] for a fist weapon (subclass 13), and `0` for anything that is not a weapon.
///
/// This is deliberately **not** [`crate::combat::weapon_skill_id`], which answers [`SKILL_UNARMED`]
/// for those same empty slots. That function serves the skill-UP and character-create paths,
/// where "no line" has to keep resolving to a line every player owns;
/// substituting it here would hand a Miscellaneous weapon the wielder's full Unarmed rank and a
/// fishing pole an Unarmed rank it never trained. The equip side splits off too
/// ([`crate::inventory::required_skill`] answers the table for those slots and overrides fist
/// weapons to `SKILL_FIST_WEAPONS`).
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::GetSkill` (:560-597) — the
/// `item_weapon_skills[MAX_ITEM_SUBCLASS_WEAPON]` table, indexed by `proto->SubClass`.
fn item_combat_skill_line(item_class: u8, item_subclass: u8) -> u16 {
    if item_class != ITEM_CLASS_WEAPON {
        return 0;
    }
    match item_subclass {
        0 => 44,             // SKILL_AXES
        1 => 172,            // SKILL_2H_AXES
        2 => 45,             // SKILL_BOWS
        3 => 46,             // SKILL_GUNS
        4 => 54,             // SKILL_MACES
        5 => 160,            // SKILL_2H_MACES
        6 => 229,            // SKILL_POLEARMS
        7 => 43,             // SKILL_SWORDS
        8 => 55,             // SKILL_2H_SWORDS
        10 => 136,           // SKILL_STAVES
        13 => SKILL_UNARMED, // fist weapons swing on Unarmed
        15 => 173,           // SKILL_DAGGERS
        16 => 176,           // SKILL_THROWN
        17 => 253,           // SKILL_ASSASSINATION (1.12's spear line)
        18 => 226,           // SKILL_CROSSBOWS
        19 => 228,           // SKILL_WANDS
        20 => SKILL_FISHING,
        // 9, 11, 12, 14 and anything past the table are a literal `0` in the reference array, and
        // `GetSkillValue(0)` is 0 — the wielder brings NO weapon skill at all.
        _ => 0,
    }
}

/// The weapon *sitting in* an attack's slot — `GetWeaponForAttack(attType)`, the one-argument
/// overload whose `nonbroken` and `useable` both default to `false`, so it filters on the item
/// class alone.
///
/// This is what the stat block reads: `Player::UpdateWeaponHitChances` asks which weapon a `+hit%`
/// aura has to *fit*, and a broken or disarmed weapon still fits its own spell requirements — only
/// a shield or a held-in-off-hand trinket does not, because it is not `ITEM_CLASS_WEAPON` at all.
/// The combat table's stricter [`usable_weapon_for_attack`] layers the two filters on top.
///
/// upstream: classic/src/game/Entities/Player.h `Player::GetWeaponForAttack(WeaponAttackType)`
/// (:1074) → classic/src/game/Entities/Player.cpp `Player::GetWeaponForAttack` (:8293).
pub(crate) fn weapon_in_slot(player: &Player, att_type: WeaponAttackType) -> Option<&OwnedItem> {
    let item = match att_type {
        WeaponAttackType::Base => player.main_hand(),
        WeaponAttackType::Off => player.off_hand(),
        WeaponAttackType::Ranged => player.ranged_weapon(),
    }?;
    // `if (!item || item->GetProto()->Class != ITEM_CLASS_WEAPON) return nullptr;`
    (item.item_class == ITEM_CLASS_WEAPON).then_some(item)
}

/// The weapon an attack actually swings with — `GetWeaponForAttack(attType, nonbroken: true,
/// useable: true)`, the argument pair every combat-table caller passes.
///
/// A shield or an off-hand trinket is not a weapon; a **broken** weapon (the durability the
/// death/attrition loss wears down reaching zero) is not one either, and neither is any weapon held
/// in a form that overrides the attack speed, or a main hand while disarmed. In each case the
/// caller falls back to Unarmed for a main-hand swing and to no skill at all for the other slots.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetWeaponForAttack` (:8293) over
/// classic/src/game/Entities/Unit.h `Unit::CanUseEquippedWeapon` and
/// classic/src/game/Entities/Item.h `Item::IsBroken`.
pub(crate) fn usable_weapon_for_attack(
    player: &Player,
    att_type: WeaponAttackType,
    disarmed: bool,
    attack_speed_overridden_form: bool,
) -> Option<&OwnedItem> {
    let item = weapon_in_slot(player, att_type)?;
    // `useable` → `CanUseEquippedWeapon(attackType)`: the shapeshift arm blocks every slot, the
    // disarm arm only the main hand (`OFF_ATTACK`/`RANGED_ATTACK` `return true`).
    if attack_speed_overridden_form {
        return None;
    }
    if att_type == WeaponAttackType::Base && disarmed {
        return None;
    }
    // `nonbroken` → `Item::IsBroken()`: `maxdurability > 0 && durability == 0`. An indestructible
    // item (max 0) is never broken however its current value reads.
    if item.max_durability > 0 && item.durability == 0 {
        return None;
    }
    Some(item)
}

/// The weapon skill an attacking PLAYER brings to one attack's hit table.
///
/// `weapon` is the already-filtered [`usable_weapon_for_attack`] result, so the three arms below
/// read exactly as the reference does: an off-hand or ranged attack with no usable weapon has no
/// skill at all (**before** the shapeshift arm, so a cat druid's ranged skill is 0 while its main
/// hand is maxed), a form that forbids the weapon is always at its level cap ("always maximized
/// `SKILL_FERAL_COMBAT` in fact"), and otherwise the item's own line — or Unarmed, bare-handed.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetWeaponSkillValue` (:4050)
pub(crate) fn weapon_skill_value(
    player: &Player,
    att_type: WeaponAttackType,
    weapon: Option<&OwnedItem>,
    no_weapon_form: bool,
    vs_player: bool,
) -> u32 {
    // `if (attType != BASE_ATTACK && !item) return 0;`
    if att_type != WeaponAttackType::Base && weapon.is_none() {
        return 0;
    }
    // `if (IsNoWeaponShapeShift()) return GetSkillMaxForLevel();`
    if no_weapon_form {
        return skill_max_for_level(player.level);
    }
    // `uint32 skill = item ? item->GetSkill() : uint32(SKILL_UNARMED);`
    let line = weapon.map_or(SKILL_UNARMED, |item| {
        item_combat_skill_line(item.item_class, item.item_subclass)
    });
    player_skill_for_combat(player, line, vs_player)
}

/// The defense skill a defending PLAYER brings to one attack's hit table.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetDefenseSkillValue` (:2984)
pub(crate) fn defense_skill_value(player: &Player, vs_player: bool) -> u32 {
    player_skill_for_combat(player, SKILL_DEFENSE, vs_player)
}

/// The shared tail of both: `GetSkillValue(line)` normally, but **in PvP always the full skill**
/// (`std::max(GetSkillMax(line), GetSkillValue(line))`, "and bonuses on top of it if present"), so
/// a player who never ground their weapon or defense line out is not punished for it by another
/// player. A line the character has no row for is `0`, and so is line `0` itself.
///
/// `GetSkillValue` is the *effective* rank — the trained value plus the `SPELL_AURA_MOD_SKILL` and
/// `SPELL_AURA_MOD_SKILL_TALENT` bonuses ([`crate::entities::SkillRank::effective_value`]) — which
/// is what makes the weapon-skill enchants and the Weapon/Defense specialization talents move the
/// hit table at all.
///
/// upstream: the `// in PvP always use full skill` line shared by
/// classic/src/game/Entities/Unit.cpp `Unit::GetWeaponSkillValue` (:4067-4070) and
/// `Unit::GetDefenseSkillValue` (:2988-2991), over
/// classic/src/game/Entities/Player.cpp `Player::GetSkillValue` / `Player::GetSkillMax`.
fn player_skill_for_combat(player: &Player, line: u16, vs_player: bool) -> u32 {
    if line == 0 {
        return 0;
    }
    let Some(rank) = player.skills.iter().find(|rank| rank.skill == line) else {
        return 0;
    };
    let value = u32::from(rank.effective_value());
    if vs_player {
        value.max(u32::from(rank.max))
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::SkillRank;
    use crate::spells::SpellMiss;

    /// A player holding `item` in the main hand with the given skill rows.
    fn wielder(level: u8, items: Vec<OwnedItem>, skills: Vec<SkillRank>) -> Player {
        let mut player = Player::test_dummy();
        player.level = level;
        player.items = items;
        player.skills = skills;
        player
    }

    fn rank(skill: u16, value: u16, max: u16) -> SkillRank {
        SkillRank {
            skill,
            value,
            max,
            temp_bonus: 0,
            perm_bonus: 0,
        }
    }

    /// A negative aura amount as the aura book stores it: `apply_passive` takes the rolled value
    /// unsigned and `cast_signed` reinterprets the bit pattern, so a debuff is passed as its
    /// two's-complement.
    fn negative(amount: i32) -> u32 {
        (-amount).cast_unsigned()
    }

    /// A weapon in the built-in equipment slot `slot`.
    fn weapon(slot: u8, subclass: u8, max_durability: u32, durability: u32) -> OwnedItem {
        let mut item = OwnedItem::test_dummy(u32::from(slot));
        item.bag = 255;
        item.slot = slot;
        item.item_class = ITEM_CLASS_WEAPON;
        item.item_subclass = subclass;
        item.max_durability = max_durability;
        item.durability = durability;
        item
    }

    #[test]
    fn the_weapon_skill_counts_the_mod_skill_aura_bonuses() {
        // Arrange: a level-60 swordsman at 295/300 wearing a +5 weapon-skill enchant.
        let mut sword_rank = rank(43, 295, 300);
        sword_rank.temp_bonus = 5;
        let player = wielder(60, vec![weapon(15, 7, 100, 100)], vec![sword_rank]);
        let held = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);

        // Act
        let skill = weapon_skill_value(&player, WeaponAttackType::Base, held, false, false);

        // Assert: `GetSkillValue` is value + bonuses, not the raw trained rank.
        assert_eq!(skill, 300);
    }

    #[test]
    fn a_player_victim_always_faces_the_attackers_full_weapon_skill() {
        // Arrange: the same swordsman, un-enchanted and 20 points short of his cap.
        let player = wielder(60, vec![weapon(15, 7, 100, 100)], vec![rank(43, 280, 300)]);
        let held = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);

        // Act: against a creature, then against a player.
        let vs_creature = weapon_skill_value(&player, WeaponAttackType::Base, held, false, false);
        let vs_player = weapon_skill_value(&player, WeaponAttackType::Base, held, false, true);

        // Assert: "in PvP always use full skill" lifts the untrained line to its maximum.
        assert_eq!(vs_creature, 280);
        assert_eq!(vs_player, 300);
    }

    #[test]
    fn a_broken_weapon_is_swung_as_a_bare_fist() {
        // Arrange: a sword worn to zero durability by the death/attrition loss.
        let player = wielder(
            60,
            vec![weapon(15, 7, 100, 0)],
            vec![rank(43, 300, 300), rank(SKILL_UNARMED, 1, 300)],
        );

        // Act
        let held = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);
        let skill = weapon_skill_value(&player, WeaponAttackType::Base, held, false, false);

        // Assert: `Item::IsBroken` hides the weapon, so the swing measures Unarmed.
        assert!(held.is_none());
        assert_eq!(skill, 1);
    }

    #[test]
    fn an_indestructible_weapon_at_zero_durability_is_not_broken() {
        // Arrange: `maxdurability = 0` items (thrown, wands of some vintage) never break.
        let player = wielder(60, vec![weapon(15, 7, 0, 0)], vec![rank(43, 300, 300)]);

        // Act
        let held = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);

        // Assert
        assert_eq!(held.map(|item| item.item_subclass), Some(7));
    }

    #[test]
    fn a_disarmed_main_hand_falls_back_to_unarmed_but_the_ranged_slot_does_not() {
        // Arrange: a sword in the main hand and a bow in the ranged slot, both usable.
        let player = wielder(
            60,
            vec![weapon(15, 7, 100, 100), weapon(17, 2, 100, 100)],
            vec![rank(43, 300, 300), rank(45, 250, 300)],
        );

        // Act: disarmed — `CanUseEquippedWeapon` blocks BASE_ATTACK only.
        let main = usable_weapon_for_attack(&player, WeaponAttackType::Base, true, false);
        let ranged = usable_weapon_for_attack(&player, WeaponAttackType::Ranged, true, false);

        // Assert
        assert!(main.is_none());
        assert_eq!(ranged.map(|item| item.item_subclass), Some(2));
    }

    #[test]
    fn an_empty_ranged_slot_brings_no_skill_at_all() {
        // Arrange: a bare-handed player — no ranged weapon.
        let player = wielder(60, Vec::new(), vec![rank(SKILL_UNARMED, 300, 300)]);

        // Act
        let base = weapon_skill_value(&player, WeaponAttackType::Base, None, false, false);
        let ranged = weapon_skill_value(&player, WeaponAttackType::Ranged, None, false, false);

        // Assert: only BASE_ATTACK falls back to Unarmed; the other slots return a flat 0.
        assert_eq!(base, 300);
        assert_eq!(ranged, 0);
    }

    #[test]
    fn a_form_that_forbids_the_weapon_is_always_at_its_level_cap() {
        // Arrange: a level-40 druid in cat form holding a barely-trained dagger.
        let player = wielder(40, vec![weapon(15, 15, 100, 100)], vec![rank(173, 1, 200)]);

        // Act: the form hides the weapon AND maximizes the skill.
        let held = usable_weapon_for_attack(
            &player,
            WeaponAttackType::Base,
            false,
            form_overrides_attack_speed(0x01),
        );
        let skill = weapon_skill_value(&player, WeaponAttackType::Base, held, true, false);

        // Assert: `GetSkillMaxForLevel()` — 40 × 5.
        assert!(held.is_none());
        assert_eq!(skill, 200);
    }

    #[test]
    fn a_no_weapon_form_still_has_no_ranged_skill() {
        // Arrange: the same cat druid, with nothing in the ranged slot.
        let player = wielder(40, Vec::new(), vec![rank(173, 1, 200)]);

        // Act
        let skill = weapon_skill_value(&player, WeaponAttackType::Ranged, None, true, false);

        // Assert: the `attType != BASE_ATTACK && !item` bail comes FIRST, before the form arm.
        assert_eq!(skill, 0);
    }

    #[test]
    fn a_miscellaneous_weapon_carries_no_weapon_skill_and_a_fishing_pole_carries_fishing() {
        // Arrange: the reference's subclass table has a literal 0 at 14 and SKILL_FISHING at 20.
        assert_eq!(item_combat_skill_line(ITEM_CLASS_WEAPON, 14), 0);
        assert_eq!(item_combat_skill_line(ITEM_CLASS_WEAPON, 11), 0);
        assert_eq!(item_combat_skill_line(ITEM_CLASS_WEAPON, 20), SKILL_FISHING);
        assert_eq!(item_combat_skill_line(ITEM_CLASS_WEAPON, 13), SKILL_UNARMED);
        // A "Miscellaneous" weapon leaves the wielder with a skill of zero, however good their
        // Unarmed is.
        let player = wielder(
            60,
            vec![weapon(15, 14, 100, 100)],
            vec![rank(SKILL_UNARMED, 300, 300)],
        );
        let held = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);

        // Act
        let skill = weapon_skill_value(&player, WeaponAttackType::Base, held, false, false);

        // Assert
        assert_eq!(skill, 0);
    }

    #[test]
    fn the_defense_skill_takes_the_same_pvp_full_skill_arm() {
        // Arrange: a level-60 with defense 280/300 and a +10 defense enchant.
        let mut defense = rank(SKILL_DEFENSE, 280, 300);
        defense.perm_bonus = 10;
        let player = wielder(60, Vec::new(), vec![defense]);

        // Act
        let vs_creature = defense_skill_value(&player, false);
        let vs_player = defense_skill_value(&player, true);

        // Assert: 290 against a creature; the max of (300, 290) against a player.
        assert_eq!(vs_creature, 290);
        assert_eq!(vs_player, 300);
    }

    #[test]
    fn a_character_with_no_defense_row_has_no_defense_at_all() {
        // Arrange: the one live character without a Defense row (the auction-house bot).
        let player = wielder(1, Vec::new(), Vec::new());

        // Act + Assert: `GetSkillValue` on an unknown line is 0, not the level cap.
        assert_eq!(defense_skill_value(&player, false), 0);
    }

    // ── The hit table actually reading these values (`MapState::melee_side`) ──────────────────

    #[tokio::test]
    async fn the_off_hand_swing_is_measured_on_the_off_hand_weapons_own_line() {
        // Arrange: a maxed sword in the main hand and a barely-trained dagger in the off hand.
        let mut fixture = super::super::harness::TestMap::new();
        let attacker = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 7, 100, 100), weapon(16, 15, 100, 100)];
            player.skills = vec![rank(43, 300, 300), rank(173, 90, 300)];
        });
        let victim = fixture.spawn_creature(|creature| creature.level = 60);

        // Act
        let main = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Base);
        let off = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Off);

        // Assert: `RollMeleeOutcomeAgainst(victim, OFF_ATTACK, …)` reaches the off hand's line.
        assert_eq!(main.attacker_skill, 300);
        assert_eq!(off.attacker_skill, 90);
    }

    /// …and the swing path really passes `OFF_ATTACK` down, not `BASE_ATTACK`: a dual-wielder whose
    /// off-hand line is untrained lands nothing with it while the main hand connects.
    ///
    /// upstream: `Unit::AttackerStateUpdate(pVictim, attType)` → `RollMeleeOutcomeAgainst`, whose
    /// `attType` reaches `GetWeaponSkillValue`.
    #[tokio::test]
    async fn the_swing_path_carries_the_off_hand_slot_down_to_the_skill_lookup() {
        // Arrange: a maxed sword in the main hand, an untrained dagger in the off hand, against a
        // level-63 creature (defense 315) — 100% miss on skill 1, ~9% on skill 300.
        let mut fixture = super::super::harness::TestMap::new();
        let attacker = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 7, 100, 100), weapon(16, 15, 100, 100)];
            player.skills = vec![rank(43, 300, 300), rank(173, 1, 300)];
        });
        let victim = fixture.spawn_creature(|creature| {
            creature.level = 63;
            creature.health = 5_000_000;
            creature.max_health = 5_000_000;
        });
        let position = fixture
            .map()
            .sim
            .map
            .get(attacker)
            .map(super::super::Entity::position)
            .expect("the attacker is on the map");
        let health = |fixture: &mut super::super::harness::TestMap| match fixture
            .map()
            .sim
            .map
            .get(victim)
        {
            Some(super::super::Entity::Creature(creature)) => creature.health,
            _ => panic!("the victim is on the map"),
        };

        // Act: 60 off-hand swings, then 60 main-hand swings.
        let before = health(&mut fixture);
        for _ in 0..60 {
            let now = tokio::time::Instant::now();
            fixture.map().swing(attacker, victim, &position, now, true);
        }
        let after_offhand = health(&mut fixture);
        for _ in 0..60 {
            let now = tokio::time::Instant::now();
            fixture.map().swing(attacker, victim, &position, now, false);
        }
        let after_mainhand = health(&mut fixture);

        // Assert
        assert_eq!(
            after_offhand, before,
            "an untrained off-hand line misses every swing"
        );
        assert!(
            after_mainhand < after_offhand,
            "the maxed main hand still connects"
        );
    }

    #[tokio::test]
    async fn a_weapon_worn_to_zero_durability_drops_the_hit_table_to_unarmed() {
        // Arrange: the death and combat-attrition durability loss has broken the sword.
        let mut fixture = super::super::harness::TestMap::new();
        let attacker = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 7, 100, 0)];
            player.skills = vec![rank(43, 300, 300), rank(SKILL_UNARMED, 25, 300)];
        });
        let victim = fixture.spawn_creature(|creature| creature.level = 60);

        // Act
        let side = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Base);

        // Assert
        assert_eq!(side.attacker_skill, 25);
    }

    #[tokio::test]
    async fn a_duel_measures_both_sides_at_their_full_skill() {
        // Arrange: two level-60s, each 40 points short of their cap on the line that matters.
        let mut fixture = super::super::harness::TestMap::new();
        let attacker = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 7, 100, 100)];
            player.skills = vec![rank(43, 260, 300)];
        });
        let victim = fixture.spawn_player(|player| {
            player.level = 60;
            player.skills = vec![rank(SKILL_DEFENSE, 260, 300)];
        });

        // Act
        let pvp = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Base);
        let creature = fixture.spawn_creature(|creature| creature.level = 60);
        let pve = fixture
            .map()
            .melee_side(attacker, creature, WeaponAttackType::Base);

        // Assert: "in PvP always use full skill" on BOTH halves — the attacker's weapon line
        // because the victim is a player, and the victim's defense because the attacker is one.
        assert_eq!(pvp.attacker_skill, 300);
        assert_eq!(pvp.victim_defense, 300);
        assert_eq!(pve.attacker_skill, 260);
    }

    /// An ability that does not draw on a weapon is rolled on the caster's LEVEL CAP, so an
    /// untrained weapon line does not make Blind whiff — while the otherwise-identical
    /// melee-damage-class ability beside it is rolled on that same untrained line and always does.
    ///
    /// upstream: the `weapon ? GetWeaponSkillValue(...) : GetSkillMaxForLevel(...)` fork of
    /// `Unit::MeleeSpellHitResult`'s effective-chance helpers, over
    /// classic/src/game/Spells/SpellMgr.h `IsSpellUseWeaponSkill`.
    #[tokio::test]
    async fn a_non_weapon_ability_is_rolled_on_the_level_cap_not_the_untrained_weapon() {
        // Arrange: a level-60 rogue whose dagger line is at 1 against a level-63 creature
        // (defense 315). On the weapon line the miss chance saturates at 100%; on the level cap
        // (300) the 15-point gap leaves a 9% miss.
        let mut fixture = super::super::harness::TestMap::new();
        let rogue = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 15, 100, 100)];
            player.skills = vec![rank(173, 1, 300)];
        });
        let victim = fixture.spawn_creature(|creature| creature.level = 63);
        // Blind: ranged damage class, no weapon requirement, no ranged slot.
        let mut blind = crate::spells::SpellTemplate::test_zeroed();
        blind.id = 2094;
        blind.dmg_class = crate::spells::DAMAGE_CLASS_RANGED;
        // A harmful effect aimed at an enemy (`TARGET_UNIT_ENEMY`), so the positive-spell
        // prologue does not short-circuit to an auto-hit.
        blind.effect[0] = 2;
        blind.implicit_target_a[0] = 6;
        // Sinister Strike: the same spell moved onto the melee damage class, which always draws
        // on the weapon.
        let mut on_the_weapon = blind.clone();
        on_the_weapon.dmg_class = crate::spells::DAMAGE_CLASS_MELEE;

        // Act
        let landed = |spell: &crate::spells::SpellTemplate, map: &mut super::super::MapState| {
            (0..400)
                .filter(|_| map.spell_hit_result(rogue, victim, spell) == SpellMiss::NONE)
                .count()
        };
        let blind_hits = landed(&blind, fixture.map());
        let strike_hits = landed(&on_the_weapon, fixture.map());

        // Assert
        assert!(
            blind_hits > 300,
            "a non-weapon ability rides the level cap, so it mostly lands: {blind_hits}/400"
        );
        assert_eq!(
            strike_hits, 0,
            "a weapon ability on a skill-1 line always misses"
        );
    }

    // ── The stat block reading the SLOT rather than always the main hand ─────────────────────────

    /// `GetWeaponForAttack(attType)` — the class-filtered slot lookup the `+hit%` stat block reads —
    /// answers nothing for an off hand holding a SHIELD, and the shield's own line for the weapon
    /// beside it. A shield is `ITEM_CLASS_ARMOR`, and upstream's very first line drops anything that
    /// is not `ITEM_CLASS_WEAPON`.
    ///
    /// Nothing in 1.12 makes this observable through `+hit` alone — all 15 weapon-fit
    /// `SPELL_AURA_MOD_HIT_CHANCE` rows are `EquippedItemClass = 2`, so a shield fails their subclass
    /// test anyway (measured 2026-08-06 against `vanilla.spell_template`). It is pinned because it
    /// is the gate, not because today's data walks into it.
    #[test]
    fn a_shield_is_not_the_off_hand_weapon_the_stat_block_reads() {
        // Arrange: a dagger in the main hand and a shield in the off hand.
        let mut shield = weapon(16, 6, 100, 100);
        shield.item_class = 4; // ITEM_CLASS_ARMOR
        let player = wielder(60, vec![weapon(15, 15, 100, 100), shield], Vec::new());

        // Act
        let main = weapon_in_slot(&player, WeaponAttackType::Base);
        let off = weapon_in_slot(&player, WeaponAttackType::Off);

        // Assert
        assert_eq!(main.map(|item| item.item_subclass), Some(15));
        assert!(off.is_none(), "a shield is not a weapon");
    }

    /// A broken or disarmed weapon still *fits* its own spell requirements — the stat block's slot
    /// lookup passes `nonbroken: false, useable: false`, unlike the hit table's.
    #[test]
    fn the_stat_blocks_slot_lookup_does_not_apply_the_hit_tables_broken_filter() {
        // Arrange: a sword worn to zero durability.
        let player = wielder(60, vec![weapon(15, 7, 100, 0)], Vec::new());

        // Act
        let stat_block = weapon_in_slot(&player, WeaponAttackType::Base);
        let hit_table = usable_weapon_for_attack(&player, WeaponAttackType::Base, false, false);

        // Assert: the two overloads disagree, exactly as upstream's do.
        assert_eq!(stat_block.map(|item| item.item_subclass), Some(7));
        assert!(hit_table.is_none());
    }

    /// A `+hit%` aura restricted to one weapon subclass is filtered against the hand that SWINGS.
    ///
    /// `m_modWeaponHitChance` is a three-slot array upstream, recomputed per hand; the port summed
    /// every swing's `+hit` against the MAIN hand, so a dual-wielder's off-hand swing inherited a
    /// bonus its own weapon does not qualify for. Live reach (measured 2026-08-06 against
    /// `vanilla.spell_template`): 15 of the 73 `SPELL_AURA_MOD_HIT_CHANCE` rows carry
    /// `EquippedItemClass = 2` with a real subclass mask — 8 + 5 melee-weapon talent ranks (one of
    /// the two sets excludes fist weapons) and 2 bow/gun/crossbow ones.
    ///
    /// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateWeaponHitChances` (:518)
    #[tokio::test]
    async fn the_off_hand_swings_plus_hit_is_filtered_against_the_off_hand_weapon() {
        // Arrange: a DAGGER-only +5 hit talent, a sword in the main hand and a dagger in the off.
        let mut daggers_only = crate::spells::SpellTemplate::test_zeroed();
        daggers_only.id = 20_189;
        daggers_only.equipped_item_class = 2; // ITEM_CLASS_WEAPON
        daggers_only.equipped_item_subclass_mask = 1 << 15; // daggers
        daggers_only.apply_aura[0] = 54; // SPELL_AURA_MOD_HIT_CHANCE
        let mut fixture = super::super::harness::TestMap::new().with_spells([daggers_only.clone()]);
        let attacker = fixture.spawn_player(|player| {
            player.level = 60;
            player.items = vec![weapon(15, 7, 100, 100), weapon(16, 15, 100, 100)];
            player.skills = vec![rank(43, 300, 300), rank(173, 300, 300)];
        });
        let victim = fixture.spawn_creature(|creature| creature.level = 60);
        fixture.map().sim.aura.book.apply_passive(
            attacker,
            &daggers_only,
            [(54, 5), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );

        // Act
        let main = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Base);
        let off = fixture
            .map()
            .melee_side(attacker, victim, WeaponAttackType::Off);

        // Assert: the sword does not fit the talent, the dagger does.
        assert!(main.attacker_hit.abs() < 1e-4, "{}", main.attacker_hit);
        assert!(
            (off.attacker_hit - 5.0).abs() < 1e-4,
            "{}",
            off.attacker_hit
        );
    }

    /// A CREATURE's `+hit%` is the raw aura sum: it has no inventory, so upstream's aura handler
    /// writes the amount straight into all three hands rather than re-running the weapon-fit scan.
    /// The port returned a flat `0.0` for every non-player, which silently dropped the one creature
    /// in 1.12 that carries such an aura — 4196 "Silithid Swarm" and its `+99` spell 6590 (measured
    /// 2026-08-06 against the live `vanilla.creature_template_addon`), a mob that is supposed never
    /// to miss.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModHitChance`'s `else` branch.
    #[tokio::test]
    async fn a_creatures_plus_hit_aura_counts_without_any_weapon_fit() {
        // Arrange: spell 6590 on a creature — weapon-neutral, but the point is that even a
        // weapon-RESTRICTED aura would count on a unit that cannot equip one.
        let mut swarm_hit = crate::spells::SpellTemplate::test_zeroed();
        swarm_hit.id = 6590;
        swarm_hit.apply_aura[0] = 54;
        swarm_hit.equipped_item_class = 2; // ITEM_CLASS_WEAPON — a fit a creature can never satisfy
        swarm_hit.equipped_item_subclass_mask = 1 << 15;
        let mut fixture = super::super::harness::TestMap::new().with_spells([swarm_hit.clone()]);
        let swarm = fixture.spawn_creature(|creature| creature.level = 1);
        let target = fixture.spawn_player(|player| player.level = 60);
        fixture.map().sim.aura.book.apply_passive(
            swarm,
            &swarm_hit,
            [(54, 99), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );

        // Act
        let side = fixture
            .map()
            .melee_side(swarm, target, WeaponAttackType::Base);

        // Assert
        assert!(
            (side.attacker_hit - 99.0).abs() < 1e-4,
            "{}",
            side.attacker_hit
        );
    }

    // ── `Unit::CalculateSpellCritChance` reaching the hand the ability swings with ───────────────

    /// A hunter carrying a bow and a melee weapon: the ability is the caller's, the two skill lines
    /// are 300 apart, and the base crit is a flat +20% aura so the agility term cannot blur it.
    fn hunter_fixture(
        bow_skill: u16,
        sword_skill: u16,
    ) -> (
        super::super::harness::TestMap,
        shared::ObjectGuid,
        shared::ObjectGuid,
    ) {
        let mut plus_crit = crate::spells::SpellTemplate::test_zeroed();
        plus_crit.id = 34_485;
        plus_crit.apply_aura[0] = crate::auras::AURA_MOD_CRIT_PERCENT;
        let mut fixture = super::super::harness::TestMap::new().with_spells([plus_crit.clone()]);
        let hunter = fixture.spawn_player(|player| {
            player.class = 3;
            player.level = 60;
            // A bow in the ranged slot (subclass 2 → SKILL_BOWS 45) and a sword in the main hand.
            player.items = vec![weapon(15, 7, 100, 100), weapon(17, 2, 100, 100)];
            player.skills = vec![rank(43, sword_skill, 300), rank(45, bow_skill, 300)];
        });
        let victim = fixture.spawn_creature(|creature| creature.level = 60);
        fixture.map().sim.aura.book.apply_passive(
            hunter,
            &plus_crit,
            [(crate::auras::AURA_MOD_CRIT_PERCENT, 20), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );
        (fixture, hunter, victim)
    }

    /// The crit percent the fixture hunter's own body brings: `Player::test_dummy` carries a single
    /// point of agility, worth `1/53` of a percent to a level-60 hunter. Every expectation below is
    /// the flat +20% aura plus this crumb, so the assertions stay exact rather than approximate.
    fn hunter_body_crit() -> f32 {
        crate::combat::crit_from_agility(3, 60, 1.0)
    }

    /// A `dmgclass = 3` ability that draws on the ranged slot.
    fn ranged_ability(uses_ranged_slot: bool) -> crate::spells::SpellTemplate {
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = 19_434;
        spell.dmg_class = crate::spells::DAMAGE_CLASS_RANGED;
        spell.effect[0] = 2; // SPELL_EFFECT_SCHOOL_DAMAGE — offensive, and crit-capable.
        if uses_ranged_slot {
            spell.attributes |= crate::spells::SPELL_ATTR_USES_RANGED_SLOT;
        }
        spell
    }

    /// A ranged ability's crit band is measured on the RANGED weapon's skill line, not on whatever
    /// melee weapon the caster happens to be holding.
    ///
    /// The port passed `BASE_ATTACK` into the band unconditionally, so every one of the 153
    /// crit-capable `dmgclass = 3` rows in 1.12 (of 237 total, measured 2026-08-06) — the whole
    /// hunter shot book — was rolled against the caster's main-hand melee skill.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateSpellCritChance` (:3837) passing
    /// `GetWeaponAttackType(spellInfo)` into `CalculateEffectiveCritChance`.
    #[tokio::test]
    async fn a_ranged_abilitys_crit_is_measured_on_the_ranged_weapons_line() {
        // Arrange: a maxed bow beside an untrained sword, and the reverse.
        let (mut bow_maxed, hunter_a, victim_a) = hunter_fixture(300, 1);
        let (mut sword_maxed, hunter_b, victim_b) = hunter_fixture(1, 300);
        let shot = ranged_ability(true);

        // Act
        let on_a_maxed_bow = bow_maxed
            .map()
            .spell_crit_chance_weapon(hunter_a, victim_a, &shot);
        let on_an_untrained_bow = sword_maxed
            .map()
            .spell_crit_chance_weapon(hunter_b, victim_b, &shot);

        // Assert: an even bow line leaves the flat +20% intact; an untrained one is suppressed by
        // 0.2 per point of the 299-point gap, well past zero. A main-hand read would answer these
        // the other way round.
        assert!(
            (on_a_maxed_bow - (20.0 + hunter_body_crit())).abs() < 1e-3,
            "{on_a_maxed_bow} — the bow is at the creature's defense"
        );
        assert!(
            on_an_untrained_bow.abs() < 1e-4,
            "{on_an_untrained_bow} — an untrained bow crits nothing"
        );
    }

    /// The same `attType` picks which crit-TAKEN aura the victim contributes: a ranged ability reads
    /// `MOD_ATTACKER_RANGED_CRIT_CHANCE` (188), a melee one `MOD_ATTACKER_MELEE_CRIT_CHANCE` (187).
    ///
    /// upstream: `CalculateEffectiveCritChance`'s `const bool ranged = (attType == RANGED_ATTACK);`
    /// feeding `victim->GetCritTakenChance(SPELL_SCHOOL_MASK_NORMAL, dmgClass)` (Unit.cpp:3758).
    #[tokio::test]
    async fn a_ranged_abilitys_crit_taken_rider_is_the_ranged_one() {
        // Arrange: both lines maxed so only the rider moves, and a victim carrying −7 ranged and
        // −3 melee crit-taken.
        let (mut fixture, hunter, victim) = hunter_fixture(300, 300);
        let mut resilience = crate::spells::SpellTemplate::test_zeroed();
        resilience.id = 31_223;
        // `MOD_ATTACKER_RANGED_CRIT_CHANCE` then `MOD_ATTACKER_MELEE_CRIT_CHANCE`: the aura KINDS
        // come from the template, and `rolled` supplies each slot's amount as a raw bit pattern.
        resilience.apply_aura = [188, 187, 0];
        fixture.map().sim.aura.book.apply_passive(
            victim,
            &resilience,
            [(188, negative(7)), (187, negative(3)), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );
        let shot = ranged_ability(true);
        let mut strike = shot.clone();
        strike.dmg_class = crate::spells::DAMAGE_CLASS_MELEE;
        strike.attributes = 0;

        // Act
        let ranged = fixture
            .map()
            .spell_crit_chance_weapon(hunter, victim, &shot);
        let melee = fixture
            .map()
            .spell_crit_chance_weapon(hunter, victim, &strike);

        // Assert
        assert!(
            (ranged - (20.0 + hunter_body_crit() - 7.0)).abs() < 1e-3,
            "{ranged}"
        );
        assert!(
            (melee - (20.0 + hunter_body_crit() - 3.0)).abs() < 1e-3,
            "{melee}"
        );
    }

    /// A ranged-damage-class ability that does NOT draw on a weapon (`IsSpellUseWeaponSkill` false —
    /// no `EquippedItemClass = ITEM_CLASS_WEAPON`, no `SPELL_ATTR_USES_RANGED_SLOT`) has its crit
    /// band measured on the caster's LEVEL CAP, so an untrained ranged line costs it nothing. 43 of
    /// the 153 crit-capable `dmgclass = 3` rows take this arm (measured 2026-08-06).
    ///
    /// upstream: `CalculateEffectiveCritChance`'s
    /// `const bool weapon = (!ability || IsSpellUseWeaponSkill(ability));` (Unit.cpp:3745).
    #[tokio::test]
    async fn a_non_weapon_ranged_ability_crits_off_the_level_cap() {
        // Arrange: an untrained bow, and the same spell with and without the ranged-slot attribute.
        let (mut fixture, hunter, victim) = hunter_fixture(1, 1);

        // Act
        let off_the_weapon =
            fixture
                .map()
                .spell_crit_chance_weapon(hunter, victim, &ranged_ability(true));
        let off_the_cap =
            fixture
                .map()
                .spell_crit_chance_weapon(hunter, victim, &ranged_ability(false));

        // Assert: level 60 × 5 = 300 meets the creature's defense, so the flat +20% survives whole.
        assert!(off_the_weapon.abs() < 1e-4, "{off_the_weapon}");
        assert!(
            (off_the_cap - (20.0 + hunter_body_crit())).abs() < 1e-3,
            "{off_the_cap}"
        );
    }
}
