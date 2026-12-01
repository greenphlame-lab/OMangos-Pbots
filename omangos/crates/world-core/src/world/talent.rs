//! Talent-reset cost and trainer eligibility, relocated verbatim from [`super`](super).
//!
//! The reset-cost ladder (`Player::resetTalentsCost`) and the class-trainer eligibility test
//! (`Creature::CanTrainAndResetTalentsOf`). Byte-identical moves — bodies, doc comments, and
//! `upstream:` provenance tags are carried unchanged.

use std::collections::HashMap;

use dbc::Dbc;

use crate::entities::{Creature, Player};

/// The talent points a spellbook spends: each talent charged **once**, for the highest rank of it
/// the book holds.
///
/// Upstream keeps this total as a running `m_usedTalentCount` (`+= GetTalentSpellCost` in
/// `Player::addSpell`, `-=` in `Player::removeSpell`) and can do so safely because `addSpell`
/// **removes every lower rank of a talent as the next one is learned** (Player.cpp:3307 —
/// `if (!disabled_case)` → `:3323 removeSpell(rankSpellId, false, false)`), so its `m_spells` never
/// holds two ranks of one talent and the running total already means "highest rank, once". It also
/// never counts a disabled spell at all (`:3424 if (newspell.disabled) return false;`, ahead of the
/// `:3432 m_usedTalentCount +=`).
///
/// A spellbook rebuilt by summing a weight per stored row has neither guarantee: a 5-rank talent
/// whose whole ladder is still in `character_spell` bills 1+2+3+4+5 = 15 instead of 5, which pushes
/// `Player::UpdateFreeTalentPoints` past `talentPointsForLevel` into its `resetTalents(true)`
/// force-wipe — and that wipe deletes the character's talent spells for good. Grouping by the
/// owning talent restores upstream's invariant without depending on the stored book being pruned.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` (the `talentPos` arm, :3307)
/// + `GetTalentSpellCost`
pub(crate) fn spent_talent_points(dbc: &Dbc, spells: &[u32]) -> u32 {
    let mut per_talent: HashMap<u32, u32> = HashMap::new();
    for &spell in spells {
        if let Some((talent, weight)) = dbc.talent_rank_position(spell) {
            let held = per_talent.entry(talent).or_insert(0);
            *held = (*held).max(weight);
        }
    }
    per_talent.values().sum()
}

/// Every rank spell in `spells` that a HIGHER rank of the same talent supersedes — the rows
/// `Player::addSpell` would already have removed as the ladder was climbed.
///
/// `Player::_LoadSpells` feeds every stored row through `addSpell`, whose talent arm walks
/// `TalentEntry::RankID` and calls `removeSpell(rankSpellId, false, false)` on each rank BELOW the
/// one being added (Player.cpp:3307-3327), so an upstream spellbook never holds two ranks of one
/// talent — and `_SaveSpells` then deletes the `PLAYERSPELL_REMOVED` rows for good. This port only
/// prunes at *learn* time (`learn_spell` → `talent_lower_ranks`), so books written before that
/// landed still carry the whole ladder.
///
/// That is not cosmetic here: a talent rank spell is a passive aura, and `apply_known_passives`
/// applies one holder per KNOWN spell id with no rank filter, so a talent held at ranks 1..5 lands
/// five holders whose modifiers sum — 1+2+3+4+5 instead of 5. Measured against the live character
/// database on 2026-08-03: 2,171 characters hold a ladder, 18,641 stored rows are superseded, and
/// 18,632 of those (99.95%) are `SPELL_ATTR_PASSIVE` spells carrying `SPELL_EFFECT_APPLY_AURA`,
/// i.e. they are all being stacked at login today. Worst live case, character guid 1999 (level 60
/// hunter): Deflection held at all five ranks (19295/19297/19298/19301/19300, base points 0/1/2/3/4)
/// applies +15% parry where the talent grants +5%, and Improved Serpent Sting (19464..19468,
/// 1/3/5/7/9) +25% where it grants +9%.
///
/// Only TALENT ranks are reported. Upstream's ability chains (`GetPrevSpellInChain`) are handled by
/// the `active`/superseded flags instead of removal, and 1,909 live characters hold superseded
/// ability ranks that must be left exactly where they are.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` (the `talentPos` arm, :3307)
pub(crate) fn superseded_talent_ranks(dbc: &Dbc, spells: &[u32]) -> Vec<u32> {
    let mut highest: HashMap<u32, u32> = HashMap::new();
    for &spell in spells {
        if let Some((talent, weight)) = dbc.talent_rank_position(spell) {
            let held = highest.entry(talent).or_insert(0);
            *held = (*held).max(weight);
        }
    }
    spells
        .iter()
        .filter(|&&spell| {
            dbc.talent_rank_position(spell)
                .is_some_and(|(talent, weight)| {
                    highest.get(&talent).copied().unwrap_or(weight) > weight
                })
        })
        .copied()
        .collect()
}

/// The next talent-reset cost (copper) from the last cost paid and when: 1g → 5g → 10g, then +5g
/// per reset to a 50g cap, decaying 5g/month back toward a 10g floor. upstream:
/// `Player::resetTalentsCost`.
pub(crate) fn next_talent_reset_cost(last_cost: u32, last_time: i64, now: i64) -> u32 {
    /// One gold in copper.
    const GOLD: u32 = 10_000;
    /// Roughly a month in seconds (the upstream `MONTH` constant).
    const MONTH: i64 = 30 * 24 * 3600;
    if last_cost < GOLD {
        return GOLD;
    }
    if last_cost < 5 * GOLD {
        return 5 * GOLD;
    }
    if last_cost < 10 * GOLD {
        return 10 * GOLD;
    }
    let months = if last_time > 0 {
        (now - last_time) / MONTH
    } else {
        0
    };
    if months > 0 {
        let decayed = i64::from(last_cost) - i64::from(5 * GOLD) * months;
        return u32::try_from(decayed.max(i64::from(10 * GOLD))).unwrap_or(10 * GOLD);
    }
    (last_cost + 5 * GOLD).min(50 * GOLD)
}

/// Whether `creature` is a class trainer of `player`'s class who may reset their talents — only
/// once the player is high enough to have spent any (level 10+). upstream:
/// `Creature::CanTrainAndResetTalentsOf`.
pub(crate) fn can_reset_talents_of(player: &Player, creature: &Creature) -> bool {
    /// `TRAINER_TYPE_CLASS`. upstream: SharedDefines.h.
    const TRAINER_TYPE_CLASS: u8 = 0;
    player.level >= 10
        && creature.trainer_type == TRAINER_TYPE_CLASS
        && creature.trainer_class == player.class
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;

    use super::*;

    #[test]
    fn talent_reset_cost_climbs_then_caps_then_decays() {
        const GOLD: u32 = 10_000;
        const MONTH: i64 = 30 * 24 * 3600;
        // First reset (never reset before) costs 1 gold, then 5, then 10.
        assert_eq!(next_talent_reset_cost(0, 0, 0), GOLD);
        assert_eq!(next_talent_reset_cost(GOLD, 0, 0), 5 * GOLD);
        assert_eq!(next_talent_reset_cost(5 * GOLD, 0, 0), 10 * GOLD);
        // Past 10 gold with no month elapsed it climbs +5 gold to a 50-gold cap.
        assert_eq!(next_talent_reset_cost(10 * GOLD, 100, 100), 15 * GOLD);
        assert_eq!(next_talent_reset_cost(50 * GOLD, 100, 100), 50 * GOLD);
        // Two months after a 50-gold reset it decays 5 gold/month toward the 10-gold floor.
        assert_eq!(
            next_talent_reset_cost(50 * GOLD, MONTH, 3 * MONTH),
            40 * GOLD
        );
        assert_eq!(
            next_talent_reset_cost(20 * GOLD, MONTH, 13 * MONTH),
            10 * GOLD
        );
    }

    /// A stored spellbook that still holds a whole talent ladder gets it pruned down to the highest
    /// rank, the way `_LoadSpells` → `addSpell`'s `removeSpell(rankSpellId, false, false)` does —
    /// and nothing else is touched: the top rank stays, a talent held at ONE rank is left alone, and
    /// a plain (non-talent) spell is never reported, because upstream keeps superseded ability ranks
    /// and only flips their `active` flag.
    ///
    /// The fixture pushes real `Talent.dbc` rows rather than using `Dbc::empty()`, whose
    /// `talent_rank_position` answers `None` for everything — against an empty store this whole path
    /// is unreachable and the test would pass without entering it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` (the `talentPos` arm, :3307)
    #[test]
    fn a_stored_talent_ladder_is_pruned_to_its_highest_rank() {
        let mut dbc = Dbc::empty();
        // Improved Heroic Strike (talent 1) at 3 ranks, and a single-rank talent beside it.
        dbc.push_talent(1, 1, [101, 102, 103, 0, 0]);
        dbc.push_talent(2, 1, [201, 0, 0, 0, 0]);
        // Rank 2 is the highest of talent 1 the book holds; 5000 is a plain trained spell.
        let book = vec![101, 102, 201, 5000];

        let superseded = superseded_talent_ranks(&dbc, &book);

        assert_eq!(
            superseded,
            vec![101],
            "only the ranks a higher rank of the SAME talent supersedes are pruned"
        );
        // And the counter is unchanged by the prune — it already charged the highest rank once.
        let kept: Vec<u32> = book
            .iter()
            .copied()
            .filter(|spell| !superseded.contains(spell))
            .collect();
        assert_eq!(kept, vec![102, 201, 5000], "the book keeps everything else");
        assert_eq!(
            spent_talent_points(&dbc, &kept),
            spent_talent_points(&dbc, &book),
            "pruning must not move the spent-point total"
        );
        // A book that is already in upstream's shape is left completely alone (idempotent, so the
        // prune is safe to re-run on every login).
        assert!(
            superseded_talent_ranks(&dbc, &kept).is_empty(),
            "a pruned book prunes to nothing on the next login"
        );
    }

    /// A warrior with one spent talent at a warrior trainer, `money` copper in hand.
    fn wipe_fixture(money: u32) -> (crate::world::harness::TestMap, ObjectGuid, ObjectGuid) {
        /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE` / `TARGET_UNIT`.
        const EFFECT_APPLY_AURA: i32 = 6;
        const AURA_MOD_RESISTANCE: u32 = 22;
        const TARGET_UNIT: u32 = 25;
        let mut visual = crate::spells::SpellTemplate::test_zeroed();
        visual.id = 14_867;
        visual.effect = [EFFECT_APPLY_AURA, 0, 0];
        visual.implicit_target_a = [TARGET_UNIT, 0, 0];
        visual.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
        visual.misc_value = [1, 0, 0];
        visual.base_dice = [1, 0, 0];
        visual.attributes_ex3 |= crate::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        let mut fixture = crate::world::harness::TestMap::new()
            .with_dbc(|dbc| {
                dbc.push_talent_tab(161, 1);
                dbc.push_talent(130, 161, [12_282, 0, 0, 0, 0]);
            })
            .with_spells([visual]);
        let warrior = fixture.spawn_player(|player| {
            player.class = 1;
            player.level = 20;
            player.money = money;
            player.spells.push(12_282);
        });
        let trainer = fixture.spawn_creature(|creature| {
            creature.npc_flags = 0x0010;
            creature.trainer_type = 0;
            creature.trainer_class = 1;
        });
        let _ = fixture.drain_packets(warrior);
        (fixture, warrior, trainer)
    }

    /// An unaffordable talent wipe is refused with "You don't have enough money"
    /// (`SMSG_BUY_FAILED`, `BUY_ERR_NOT_ENOUGHT_MONEY`, no vendor, no item) before the empty
    /// `MSG_TALENT_WIPE_CONFIRM`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::resetTalents` (:3762-3766) +
    /// classic/src/game/Entities/SkillHandler.cpp `HandleTalentWipeConfirmOpcode` (:54-61)
    #[tokio::test]
    async fn an_unaffordable_talent_wipe_reports_the_missing_money() {
        let (mut fixture, warrior, trainer) = wipe_fixture(0);

        fixture.map().talent_wipe_confirm(warrior, trainer);

        let sent: Vec<(wire::ServerOpcode, Vec<u8>)> = fixture
            .drain_packets(warrior)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body } => Some((opcode, body)),
                _ => None,
            })
            .collect();
        let (buy_failed, _) = wire::server::vendor::buy_failed(
            0,
            0,
            wire::server::vendor::buy_result::NOT_ENOUGH_MONEY,
            0,
        );
        assert_eq!(
            sent.iter().map(|(opcode, _)| *opcode).collect::<Vec<_>>(),
            vec![buy_failed, wire::opcodes::MSG_TALENT_WIPE_CONFIRM],
        );
        assert_eq!(
            sent.first().map(|(_, body)| body.clone()),
            Some(
                wire::server::vendor::buy_failed(
                    0,
                    0,
                    wire::server::vendor::buy_result::NOT_ENOUGH_MONEY,
                    0
                )
                .1
            ),
        );
    }

    /// The wipe runs the full `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)` gate, not
    /// only the trainer flag: a trainer out of reach, or one that is dead, wipes nothing.
    ///
    /// upstream: classic/src/game/Entities/SkillHandler.cpp `HandleTalentWipeConfirmOpcode` (:44)
    #[tokio::test]
    async fn a_talent_wipe_needs_an_interactable_trainer() {
        for (setup, why) in [
            (
                (|creature: &mut crate::entities::Creature| creature.position.x = 30.0)
                    as fn(&mut crate::entities::Creature),
                "a trainer 30 yards away",
            ),
            (
                |creature: &mut crate::entities::Creature| creature.health = 0,
                "a dead trainer",
            ),
        ] {
            let (mut fixture, warrior, trainer) = wipe_fixture(1_000_000);
            if let Some(crate::entities::Entity::Creature(creature)) =
                fixture.map().sim.map.get_mut(trainer)
            {
                setup(creature);
            }

            fixture.map().talent_wipe_confirm(warrior, trainer);

            assert!(
                fixture.sent_opcodes(warrior).is_empty(),
                "{why} answers nothing"
            );
            let kept = matches!(fixture.map().sim.map.get(warrior),
                Some(crate::entities::Entity::Player(p)) if p.spells.contains(&12_282));
            assert!(kept, "{why} wipes no talent");
        }
    }

    /// The "Untalent Visual Effect" (14867) is cast BY THE TRAINER at the player.
    ///
    /// upstream: classic/src/game/Entities/SkillHandler.cpp `HandleTalentWipeConfirmOpcode` (:63)
    /// — `unit->CastSpell(_player, 14867, TRIGGERED_OLD_TRIGGERED)`
    #[tokio::test]
    async fn the_untalent_visual_is_cast_by_the_trainer() {
        let (mut fixture, warrior, trainer) = wipe_fixture(1_000_000);

        fixture.map().talent_wipe_confirm(warrior, trainer);

        let casters: Vec<ObjectGuid> = fixture
            .map()
            .sim
            .aura
            .book
            .of(warrior)
            .iter()
            .filter(|aura| aura.spell == 14_867)
            .map(|aura| aura.caster)
            .collect();
        assert_eq!(casters, vec![trainer]);
    }
}
